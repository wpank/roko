//! `roko show` state inspection command.
//!
//! Every spend figure here is read where `roko status` reads it, so the two never disagree
//! (design system §4.8, find-765147): the workspace's spend, by model, task and day, from the
//! cost ledger (`.roko/learn/costs.jsonl`), one row per model call; and each plan run's SPENT
//! from its checkpoint, as `roko status` and `roko plan status` list it
//! ([`roko_cli::status_view::collect`]). Gate pass rates and the per-turn history come from the
//! efficiency log, which says nothing about spend that the ledger does not.

use crate::*;
use chrono::{DateTime, NaiveDate, Utc};
use roko_cli::DashboardData;
use roko_cli::status_view::RunEntry;
use roko_cli::term_style;
use roko_cli::tui::dashboard::AgentSummary;
use roko_fs::RokoLayout;
use roko_learn::costs_db::CostRecord;
use roko_learn::efficiency::AgentEfficiencyEvent;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShowSubject {
    Overview,
    Costs,
    Agents,
    Knowledge,
    Plans,
    Learning,
    History,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ShowTarget {
    Subject(ShowSubject),
    WorkId(String),
}

impl ShowTarget {
    fn parse(subject: Option<String>) -> Self {
        let Some(subject) = subject else {
            return Self::Subject(ShowSubject::Overview);
        };
        let normalized = subject.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "" | "overview" | "summary" => Self::Subject(ShowSubject::Overview),
            "cost" | "costs" => Self::Subject(ShowSubject::Costs),
            "agent" | "agents" => Self::Subject(ShowSubject::Agents),
            "knowledge" | "know" | "neuro" => Self::Subject(ShowSubject::Knowledge),
            "plan" | "plans" => Self::Subject(ShowSubject::Plans),
            "learning" | "learn" | "router" | "routing" => Self::Subject(ShowSubject::Learning),
            "history" | "events" | "log" => Self::Subject(ShowSubject::History),
            _ => Self::WorkId(subject),
        }
    }
}

/// Default `--since` span of the activity views.
const DEFAULT_ACTIVITY_WINDOW: &str = "7d";

/// How many of the latest plan runs `roko show costs` lists (backlog 2122).
const RECENT_RUNS: usize = 10;

/// The efficiency events the activity views count, from `--since`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivityWindow {
    /// Every recorded event (`--since all`).
    All,
    /// Events at or after this time.
    Since(DateTime<Utc>),
}

impl ActivityWindow {
    /// Parse `--since`: `all`, a span back from `now` (`30m`, `24h`, `7d`, `2w`), a
    /// `YYYY-MM-DD` date (its midnight UTC) or an RFC 3339 time. `None` is the default span.
    fn parse(value: Option<&str>, now: DateTime<Utc>) -> Result<Self> {
        let value = value.unwrap_or(DEFAULT_ACTIVITY_WINDOW).trim();
        if value.eq_ignore_ascii_case("all") {
            return Ok(Self::All);
        }
        if let Some(span) = parse_span(value) {
            // A span reaching past the earliest representable time covers everything.
            return Ok(now.checked_sub_signed(span).map_or(Self::All, Self::Since));
        }
        if let Ok(time) = DateTime::parse_from_rfc3339(value) {
            return Ok(Self::Since(time.with_timezone(&Utc)));
        }
        NaiveDate::parse_from_str(value, "%Y-%m-%d")
            .ok()
            .and_then(|date| date.and_hms_opt(0, 0, 0))
            .map(|midnight| Self::Since(midnight.and_utc()))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "--since {value}: expected a span such as 24h or 7d, YYYY-MM-DD, an RFC 3339 \
                     time, or all"
                )
            })
    }

    /// Whether an event stamped `timestamp` is in the window.
    fn contains(self, timestamp: &str) -> bool {
        self.includes(event_time(timestamp))
    }

    /// Whether an event at `time` is in the window. Under a cutoff, an event whose time is
    /// unknown is out: nothing shows that it is recent.
    fn includes(self, time: Option<DateTime<Utc>>) -> bool {
        match self {
            Self::All => true,
            Self::Since(cutoff) => time.is_some_and(|time| time >= cutoff),
        }
    }

    fn label(self) -> String {
        match self {
            Self::All => String::from("all time"),
            Self::Since(cutoff) => format!("since {}", cutoff.format("%Y-%m-%d %H:%M UTC")),
        }
    }
}

/// A `--since` span such as `30m`, `24h`, `7d` or `2w`.
fn parse_span(value: &str) -> Option<chrono::Duration> {
    let unit = value.chars().last()?;
    let count = value[..value.len() - unit.len_utf8()]
        .parse::<i64>()
        .ok()
        .filter(|count| *count > 0)?;
    match unit {
        'm' => chrono::Duration::try_minutes(count),
        'h' => chrono::Duration::try_hours(count),
        'd' => chrono::Duration::try_days(count),
        'w' => chrono::Duration::try_weeks(count),
        _ => None,
    }
}

/// The time of an efficiency event (its RFC 3339 `timestamp`), if it parses.
fn event_time(timestamp: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(timestamp)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

#[derive(Debug)]
struct ShowState {
    workdir: PathBuf,
    layout: RokoLayout,
    data: DashboardData,
    work_items: Vec<WorkItemSummary>,
    /// The `--since` window of the activity views.
    window: ActivityWindow,
    /// The workspace's model calls and what each cost: the cost ledger,
    /// `.roko/learn/costs.jsonl`.
    costs: Vec<CostRecord>,
    /// The plan runs, newest first, as `roko status` lists them, each with
    /// its SPENT.
    runs: Vec<RunEntry>,
}

#[derive(Debug, Clone)]
struct WorkItemSummary {
    id: String,
    kind: String,
    status: String,
    prompt: String,
    tasks_done: Option<usize>,
    tasks_total: Option<usize>,
    cost_usd: Option<f64>,
    created: Option<String>,
    source: PathBuf,
    modified_ms: u64,
}

/// What some model calls spent: rows of the cost ledger.
#[derive(Debug, Default)]
struct CostAggregate {
    calls: usize,
    input_tokens: u64,
    output_tokens: u64,
    cost_usd: f64,
}

impl CostAggregate {
    fn record(&mut self, call: &CostRecord) {
        self.calls += 1;
        self.input_tokens += call.input_tokens;
        self.output_tokens += call.output_tokens;
        self.cost_usd += call.cost_usd;
    }
}

/// Turns that carry a gate verdict, and how many of those passed.
#[derive(Debug, Default)]
struct GateVerdicts {
    verdicts: usize,
    passed: usize,
}

/// `roko show`'s options, as clap parses them. `--dashboard` and
/// `--follow` show no subject, so they refuse one and `--since` rather than
/// drop them.
#[derive(Debug, clap::Args)]
pub(crate) struct ShowArgs {
    /// Open the interactive TUI dashboard.
    #[arg(long, conflicts_with_all = ["subject", "since"])]
    pub(crate) dashboard: bool,
    /// Stream the live events of this workspace's roko serve until Ctrl+C: a
    /// line each on stderr, or with `--json` one JSON object per line on
    /// stdout.
    #[arg(long, short = 'f', conflicts_with_all = ["dashboard", "subject", "since"])]
    pub(crate) follow: bool,
    /// The roko serve `--follow` streams from (default: the one serving this
    /// workspace, else http://localhost:6677).
    #[arg(long, value_name = "URL", requires = "follow")]
    pub(crate) serve_url: Option<String>,
    /// One of: costs, agents, knowledge, plans, learning, history, or a work id.
    #[arg(value_name = "SUBCOMMAND_OR_WORK_ID")]
    pub(crate) subject: Option<String>,
    /// Count recent activity since WHEN: a span such as 24h or 7d, a YYYY-MM-DD date, an
    /// RFC 3339 time, or `all` (default: 7d).
    #[arg(long, value_name = "WHEN")]
    pub(crate) since: Option<String>,
}

pub(crate) async fn cmd_show(cli: &Cli, args: ShowArgs) -> Result<i32> {
    let ShowArgs {
        dashboard: live,
        follow,
        serve_url,
        subject,
        since,
    } = args;
    if live {
        return super::dashboard::cmd_dashboard(cli, None, false, false, None).await;
    }
    if follow {
        return follow_events(cli, serve_url).await;
    }

    let workdir = resolve_workdir(cli);
    let window = ActivityWindow::parse(since.as_deref(), Utc::now())?;
    // Read-only state inspection: shared lock allows coexistence with an
    // active plan runner (which holds only the runner lock, not the workspace
    // lock).
    let _lock = roko_cli::workspace_lock::acquire_workspace_lock_shared(
        roko_fs::RokoLayout::for_project(&workdir).root(),
    )?;
    let state = load_show_state(&workdir, window).await;
    let target = ShowTarget::parse(subject);
    if cli.json {
        let value = render_json(&state, target)?;
        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(EXIT_SUCCESS);
    }
    let output = match target {
        ShowTarget::Subject(ShowSubject::Overview) => render_overview(&state),
        ShowTarget::Subject(ShowSubject::Costs) => render_costs(&state),
        ShowTarget::Subject(ShowSubject::Agents) => render_agents(&state),
        ShowTarget::Subject(ShowSubject::Knowledge) => render_knowledge(&state),
        ShowTarget::Subject(ShowSubject::Plans) => render_plans(&state),
        ShowTarget::Subject(ShowSubject::Learning) => render_learning(&state),
        ShowTarget::Subject(ShowSubject::History) => render_history(&state),
        ShowTarget::WorkId(work_id) => render_work_detail(&state, &work_id)?,
    };

    print!("{output}");
    Ok(EXIT_SUCCESS)
}

/// `roko show --follow`: stream the live events of a roko serve until
/// Ctrl+C, as text lines on stderr or, with `--json`, one JSON object per
/// line on stdout. The serve is the one `--serve-url` names, else the one
/// serving this workspace (the lookup `roko serve status` makes), else
/// [`roko_cli::DEFAULT_SERVE_URL`]. Failing to reach it, or its refusal of
/// every credential, is the command's error, which `main` prints.
async fn follow_events(cli: &Cli, serve_url: Option<String>) -> Result<i32> {
    let workdir = resolve_workdir(cli);
    let workspace_serve =
        roko_cli::serve_client::discover_workspace_server(&workdir).map(|served| served.url);
    let url = serve_url
        .or_else(|| workspace_serve.clone())
        .unwrap_or_else(|| roko_cli::DEFAULT_SERVE_URL.to_string());
    let credentials = follow_credentials(&url, workspace_serve.as_deref(), &workdir);
    let client = roko_cli::runner::SseStreamClient::new(&url, cli.color.should_color())
        .with_credentials(credentials)
        .json_lines(cli.json);
    let cancel = tokio_util::sync::CancellationToken::new();
    let cancel_for_signal = cancel.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        cancel_for_signal.cancel();
    });
    eprintln!(
        "Streaming events from {}/api/events (Ctrl+C to stop)...",
        url.trim_end_matches('/')
    );
    client.stream(cancel).await?;
    Ok(EXIT_SUCCESS)
}

/// The credentials `--follow` sends to `url`: to this workspace's own serve
/// (`workspace_serve`), those its clients send
/// ([`roko_cli::serve_client::workspace_credentials`]: an API key, then the
/// launch token); to any other server only the API key the CLI resolves
/// (`ROKO_API_KEY`, `[serve.auth]`, `roko login`), so the workspace's launch
/// token never goes to another server.
fn follow_credentials(
    url: &str,
    workspace_serve: Option<&str>,
    workdir: &Path,
) -> Vec<reqwest::header::HeaderMap> {
    let is_url = |served: &str| served.trim_end_matches('/') == url.trim_end_matches('/');
    if workspace_serve.is_some_and(is_url) {
        return roko_cli::serve_client::workspace_credentials(workdir);
    }
    let auth = roko_core::config::loader::load_config_unified(workdir)
        .map(|config| config.serve.auth)
        .unwrap_or_default();
    roko_cli::auth::resolve_api_key(&auth, None)
        .map(|key| key.headers())
        .into_iter()
        .collect()
}

async fn load_show_state(workdir: &Path, window: ActivityWindow) -> ShowState {
    let layout = RokoLayout::for_project(workdir);
    let data = DashboardData::load_best_effort(workdir);
    let ledger = layout.learn_dir().join("costs.jsonl");
    let costs = match roko_learn::costs_log::CostsLog::at(&ledger)
        .read_all()
        .await
    {
        Ok(costs) => costs,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => {
            tracing::warn!(path = %ledger.display(), %error, "cannot read the cost ledger");
            Vec::new()
        }
    };
    let work_items = collect_work_items(workdir, &layout, &data, &costs);
    let runs = roko_cli::status_view::collect(workdir).await.runs;
    ShowState {
        workdir: workdir.to_path_buf(),
        layout,
        data,
        work_items,
        window,
        costs,
        runs,
    }
}

fn render_overview(state: &ShowState) -> String {
    let mut out = header(state, "overview");
    push_window(&mut out, state.window);
    push_section(&mut out, "work items");
    if state.work_items.is_empty() {
        push_empty(
            &mut out,
            "No work items found in .roko/work, .roko/jobs, or plans.",
        );
    } else {
        for item in state.work_items.iter().take(8) {
            push_work_item_row(&mut out, item);
        }
    }

    push_section(&mut out, "agents");
    let agents = agent_rows(state);
    if agents.rows.is_empty() && agents.stale == 0 {
        push_empty(
            &mut out,
            "No agents found in the durable Runner projection or efficiency events.",
        );
    } else {
        for row in agents.rows.iter().take(6) {
            push_kv(&mut out, &row.id, &row.summary);
        }
        push_stale_agents(&mut out, &agents, state.window);
    }

    push_section(&mut out, "costs");
    let total = cost_total(window_costs(state));
    push_kv(
        &mut out,
        "total",
        &format!(
            "{} across {} call(s)",
            term_style::money(total.cost_usd),
            total.calls
        ),
    );
    push_kv(
        &mut out,
        "tokens",
        &format!(
            "{} input, {} output",
            term_style::count(total.input_tokens),
            term_style::count(total.output_tokens)
        ),
    );

    push_section(&mut out, "learning");
    push_learning_summary(state, &mut out);
    push_section(&mut out, "try");
    push_empty(
        &mut out,
        "roko show costs | roko show agents | roko show learning | roko show <work-id>",
    );
    out
}

fn render_costs(state: &ShowState) -> String {
    let mut out = header(state, "costs");
    push_window(&mut out, state.window);
    let calls = window_costs(state);
    let total = cost_total(calls.iter().copied());
    push_section(&mut out, "summary");
    push_kv(&mut out, "calls", &total.calls.to_string());
    push_kv(&mut out, "total cost", &term_style::money(total.cost_usd));
    push_kv(
        &mut out,
        "avg call cost",
        &term_style::money(if total.calls == 0 {
            0.0
        } else {
            total.cost_usd / total.calls as f64
        }),
    );
    push_kv(
        &mut out,
        "gate pass rate",
        &format_pass_rate(&gate_verdicts(window_events(state))),
    );
    if state.window != ActivityWindow::All {
        let all_time = cost_total(&state.costs);
        push_kv(
            &mut out,
            "all time",
            &format!(
                "{} across {} call(s)",
                term_style::money(all_time.cost_usd),
                all_time.calls
            ),
        );
    }

    let by_model = cost_by_model(&calls);
    push_section(&mut out, "by model");
    if by_model.is_empty() {
        push_empty(&mut out, &no_cost_events("model", state.window));
    } else {
        for (model, aggregate) in by_model {
            push_kv(
                &mut out,
                &model,
                &format!(
                    "{} | {} call(s) | {} in / {} out",
                    term_style::money(aggregate.cost_usd),
                    aggregate.calls,
                    term_style::count(aggregate.input_tokens),
                    term_style::count(aggregate.output_tokens)
                ),
            );
        }
    }

    let by_task = cost_by_task(&calls);
    push_section(&mut out, "by task");
    if by_task.is_empty() {
        push_empty(&mut out, &no_cost_events("task", state.window));
    } else {
        for (task, aggregate) in by_task.into_iter().take(12) {
            push_kv(
                &mut out,
                &task,
                &format!(
                    "{} | {} call(s)",
                    term_style::money(aggregate.cost_usd),
                    aggregate.calls
                ),
            );
        }
    }

    let by_day = cost_by_day(&calls);
    push_section(&mut out, "by day");
    if by_day.is_empty() {
        push_empty(&mut out, &no_cost_events("dated", state.window));
    } else {
        for (day, aggregate) in by_day {
            push_kv(
                &mut out,
                &day,
                &format!(
                    "{} | {} call(s)",
                    term_style::money(aggregate.cost_usd),
                    aggregate.calls
                ),
            );
        }
    }

    push_recent_runs(&mut out, state);
    out
}

/// The latest plan runs in the window, newest first, as `roko status` lists
/// them: when each last changed, how it stands, its tasks and its SPENT.
fn push_recent_runs(out: &mut String, state: &ShowState) {
    push_section(out, "recent runs");
    let runs = window_runs(state);
    if runs.is_empty() {
        push_empty(
            out,
            &format!("No plan run {} in .roko/state/graph.", state.window.label()),
        );
        return;
    }
    for run in runs {
        let at = DateTime::<Utc>::from_timestamp_millis(run.at_ms).map_or_else(
            || String::from("undated"),
            |time| time.format("%Y-%m-%d %H:%M").to_string(),
        );
        push_kv(
            out,
            &at,
            &format!(
                "{} | {} | {}/{} task(s) passed | {}",
                run.name,
                run_state(run),
                run.tasks.0,
                run.tasks.1,
                term_style::money(run.spent_usd)
            ),
        );
    }
}

/// The runs in the `--since` window, newest first, at most [`RECENT_RUNS`].
fn window_runs(state: &ShowState) -> Vec<&RunEntry> {
    state
        .runs
        .iter()
        .filter(|run| {
            state
                .window
                .includes(DateTime::<Utc>::from_timestamp_millis(run.at_ms))
        })
        .take(RECENT_RUNS)
        .collect()
}

/// A run's state, in the words `roko status --json` uses.
fn run_state(run: &RunEntry) -> String {
    serde_json::to_value(run.state)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn render_agents(state: &ShowState) -> String {
    let mut out = header(state, "agents");
    push_window(&mut out, state.window);
    let agents = agent_rows(state);
    push_section(&mut out, "agents");
    if agents.rows.is_empty() && agents.stale == 0 {
        push_empty(
            &mut out,
            "No agents found in the durable Runner projection or .roko/learn/efficiency.jsonl.",
        );
    } else {
        for row in &agents.rows {
            push_kv(&mut out, &row.id, &row.summary);
        }
        push_stale_agents(&mut out, &agents, state.window);
    }
    out
}

fn render_knowledge(state: &ShowState) -> String {
    let mut out = header(state, "knowledge");
    let entries = &state.data.knowledge_entries;
    push_section(&mut out, "store");
    push_kv(
        &mut out,
        "path",
        &display_rel(
            &state.workdir,
            &state.layout.root().join("neuro").join("knowledge.jsonl"),
        ),
    );
    push_kv(&mut out, "entries", &entries.len().to_string());

    push_section(&mut out, "recent entries");
    if entries.is_empty() {
        push_empty(
            &mut out,
            "No knowledge entries found in .roko/neuro/knowledge.jsonl.",
        );
    } else {
        let mut sorted = entries.clone();
        sorted.sort_by_key(|e| std::cmp::Reverse(e.created_at));
        for entry in sorted.iter().take(12) {
            let tags = if entry.tags.is_empty() {
                String::from("no tags")
            } else {
                entry.tags.join(", ")
            };
            push_kv(
                &mut out,
                &entry.id,
                &format!(
                    "{} | {} | conf {:.2} | {} | {}",
                    entry.kind, entry.tier, entry.confidence, tags, entry.content_preview
                ),
            );
        }
    }
    out
}

fn render_plans(state: &ShowState) -> String {
    let mut out = header(state, "plans");

    push_section(&mut out, "all plans");
    if state.data.plans.is_empty() {
        push_empty(&mut out, "No plans found in plans/ or .roko/plans.");
    } else {
        for plan in &state.data.plans {
            let status = plan_state(plan);
            push_kv(
                &mut out,
                &plan.id,
                &format!(
                    "{} | {} | tasks {}/{} done, {} failed",
                    status, plan.title, plan.tasks_done, plan.task_count, plan.tasks_failed
                ),
            );
            if let Some(error) = plan.last_error.as_deref().filter(|error| !error.is_empty()) {
                push_kv(&mut out, "last error", error);
            }
        }
    }
    out
}

fn render_learning(state: &ShowState) -> String {
    let mut out = header(state, "learning");
    push_section(&mut out, "routing");
    let router = &state.data.cascade_router;
    if router.model_slugs.is_empty() && router.confidence_stats.is_empty() {
        push_empty(
            &mut out,
            "No cascade router state found in .roko/learn/cascade-router.json.",
        );
    } else {
        push_kv(&mut out, "models", &router.model_slugs.join(", "));
        for (model, stats) in router.confidence_stats.iter() {
            push_kv(
                &mut out,
                model,
                &format!(
                    "{} success over {} trial(s)",
                    term_style::percent(ratio(stats.successes as usize, stats.trials as usize)),
                    stats.trials
                ),
            );
        }
    }

    push_section(&mut out, "experiments");
    if state.data.experiments.is_empty() {
        push_empty(
            &mut out,
            "No prompt experiments found in .roko/learn/experiments.json.",
        );
    } else {
        for experiment in state.data.experiments.iter().take(10) {
            let winner = experiment.winner_id.as_deref().unwrap_or("none");
            push_kv(
                &mut out,
                &experiment.experiment_id,
                &format!(
                    "{} | {} variant(s) | {} trial(s) | winner {}",
                    experiment.status, experiment.active_variants, experiment.total_trials, winner
                ),
            );
        }
    }

    push_section(&mut out, "gates");
    if state.data.gate_results_page.gate_rows.is_empty() {
        push_empty(
            &mut out,
            "No gate signal rows found in .roko/engrams.jsonl.",
        );
    } else {
        for gate in state.data.gate_results_page.gate_rows.iter().take(10) {
            push_kv(
                &mut out,
                &gate.gate_name,
                &format!(
                    "{} pass | {} run(s) | avg {}",
                    term_style::percent(gate.pass_rate),
                    gate.total_runs,
                    term_style::duration_ms(gate.avg_duration_ms)
                ),
            );
        }
    }

    push_section(&mut out, "c-factor");
    if let Some(cfactor) = &state.data.cfactor {
        push_kv(&mut out, "overall", &format!("{:.2}", cfactor.overall));
        push_kv(
            &mut out,
            "cost efficiency",
            &term_style::percent(cfactor.components.cost_efficiency),
        );
        push_kv(
            &mut out,
            "knowledge growth",
            &term_style::percent(cfactor.components.knowledge_growth),
        );
    } else {
        push_empty(
            &mut out,
            "No C-Factor snapshots found in .roko/learn/c-factor.jsonl.",
        );
    }
    out
}

fn render_history(state: &ShowState) -> String {
    let mut out = header(state, "history");
    push_section(&mut out, "recent turns");
    if state.data.efficiency_events.is_empty() {
        push_empty(
            &mut out,
            "No efficiency events found in .roko/learn/efficiency.jsonl.",
        );
    } else {
        for event in state.data.efficiency_events.iter().rev().take(12).rev() {
            push_kv(
                &mut out,
                &event.timestamp,
                &format!(
                    "{}:{} | {} | {} | {}",
                    event.plan_id,
                    event.task_id,
                    event.agent_id,
                    event.model,
                    term_style::money(event.cost_usd)
                ),
            );
        }
    }
    out
}

/// The failure for a subject `roko show` does not know: neither one of its
/// sections nor a work item's id (exit 1, `not_found`, find-d93b6c).
fn unknown_subject(work_id: &str) -> anyhow::Error {
    roko_cli::cli_output::CommandFailure::not_found(format!(
        "`{work_id}` is not a recognised subject or work-item ID"
    ))
    .with_hint(
        "the subjects are overview, costs, agents, knowledge, plans, learning and history; \
         `roko show` with no argument gives the overview",
    )
    .into()
}

fn render_work_detail(state: &ShowState, work_id: &str) -> Result<String> {
    let Some(item) = state.work_items.iter().find(|item| item.id == work_id) else {
        return Err(unknown_subject(work_id));
    };

    let mut out = header(state, work_id);
    push_section(&mut out, "work item");
    push_kv(&mut out, "id", &item.id);
    push_kv(&mut out, "kind", &item.kind);
    push_kv(&mut out, "status", &item.status);
    push_kv(
        &mut out,
        "source",
        &display_rel(&state.workdir, &item.source),
    );
    if !item.prompt.is_empty() {
        push_kv(&mut out, "prompt", &item.prompt);
    }
    if let Some(created) = &item.created {
        push_kv(&mut out, "created", created);
    }
    if item.tasks_done.is_some() || item.tasks_total.is_some() {
        push_kv(
            &mut out,
            "tasks",
            &format!(
                "{}/{}",
                item.tasks_done.unwrap_or_default(),
                item.tasks_total.unwrap_or_default()
            ),
        );
    }
    if let Some(cost) = item.cost_usd {
        push_kv(&mut out, "cost", &term_style::money(cost));
    }

    if let Some(plan) = state.data.plans.iter().find(|plan| plan.id == item.id) {
        push_section(&mut out, "plan");
        push_kv(&mut out, "title", &plan.title);
        push_kv(
            &mut out,
            "tasks",
            &format!(
                "{}/{} done, {} failed",
                plan.tasks_done, plan.task_count, plan.tasks_failed
            ),
        );
        if let Some(error) = plan.last_error.as_deref().filter(|error| !error.is_empty()) {
            push_kv(&mut out, "last error", error);
        }
    }

    let related_costs = cost_total(
        state
            .costs
            .iter()
            .filter(|call| call.plan_id == item.id || call.task_id == item.id),
    );
    push_section(&mut out, "costs");
    if related_costs.calls == 0 {
        push_empty(
            &mut out,
            "No related model calls in .roko/learn/costs.jsonl.",
        );
    } else {
        push_kv(&mut out, "calls", &related_costs.calls.to_string());
        push_kv(&mut out, "cost", &term_style::money(related_costs.cost_usd));
        push_kv(
            &mut out,
            "tokens",
            &format!(
                "{} input, {} output",
                term_style::count(related_costs.input_tokens),
                term_style::count(related_costs.output_tokens)
            ),
        );
    }

    Ok(out)
}

/// `roko show --json`: each view as one JSON object, over the same data and `--since` window
/// as its text, with the subject, the workspace and the window at the top level.
fn render_json(state: &ShowState, target: ShowTarget) -> Result<Value> {
    let (subject, body) = match target {
        ShowTarget::Subject(ShowSubject::Overview) => ("overview", overview_json(state)),
        ShowTarget::Subject(ShowSubject::Costs) => ("costs", costs_json(state)),
        ShowTarget::Subject(ShowSubject::Agents) => {
            ("agents", agents_json(&agent_rows(state), usize::MAX))
        }
        ShowTarget::Subject(ShowSubject::Knowledge) => ("knowledge", knowledge_json(state)),
        ShowTarget::Subject(ShowSubject::Plans) => ("plans", plans_json(state)),
        ShowTarget::Subject(ShowSubject::Learning) => ("learning", learning_json(state)),
        ShowTarget::Subject(ShowSubject::History) => ("history", history_json(state)),
        ShowTarget::WorkId(work_id) => ("work-item", work_detail_json(state, &work_id)?),
    };
    let mut out = serde_json::Map::new();
    out.insert("subject".into(), subject.into());
    out.insert("workdir".into(), state.workdir.display().to_string().into());
    out.insert("window".into(), window_json(state.window));
    if let Value::Object(body) = body {
        out.extend(body);
    }
    Ok(Value::Object(out))
}

fn window_json(window: ActivityWindow) -> Value {
    let since = match window {
        ActivityWindow::All => Value::Null,
        ActivityWindow::Since(cutoff) => cutoff.to_rfc3339().into(),
    };
    serde_json::json!({ "label": window.label(), "since": since })
}

fn cost_json(aggregate: &CostAggregate) -> Value {
    serde_json::json!({
        "calls": aggregate.calls,
        "cost_usd": aggregate.cost_usd,
        "input_tokens": aggregate.input_tokens,
        "output_tokens": aggregate.output_tokens,
    })
}

fn work_item_json(state: &ShowState, item: &WorkItemSummary) -> Value {
    serde_json::json!({
        "id": item.id,
        "kind": item.kind,
        "status": item.status,
        "prompt": item.prompt,
        "created": item.created,
        "tasks_done": item.tasks_done,
        "tasks_total": item.tasks_total,
        "cost_usd": item.cost_usd,
        "source": display_rel(&state.workdir, &item.source),
    })
}

/// The first `limit` agent rows, and how many older agents the window hides.
fn agents_json(agents: &AgentRows, limit: usize) -> Value {
    let rows: Vec<Value> = agents
        .rows
        .iter()
        .take(limit)
        .map(|row| serde_json::json!({ "id": row.id, "summary": row.summary }))
        .collect();
    serde_json::json!({ "agents": rows, "stale_agents_hidden": agents.stale })
}

fn learning_summary_json(state: &ShowState) -> Value {
    let router = &state.data.cascade_router;
    let trials: u64 = router
        .confidence_stats
        .values()
        .map(|stats| stats.trials)
        .sum();
    let successes: u64 = router
        .confidence_stats
        .values()
        .map(|stats| stats.successes)
        .sum();
    serde_json::json!({
        "routing_trials": trials,
        "routing_successes": successes,
        "experiments": state.data.experiments.len(),
        "cfactor": state.data.cfactor.as_ref().map(|cfactor| cfactor.overall),
    })
}

fn overview_json(state: &ShowState) -> Value {
    let work_items: Vec<Value> = state
        .work_items
        .iter()
        .take(8)
        .map(|item| work_item_json(state, item))
        .collect();
    let agents = agents_json(&agent_rows(state), 6);
    serde_json::json!({
        "work_items": work_items,
        "agents": agents["agents"],
        "stale_agents_hidden": agents["stale_agents_hidden"],
        "costs": cost_json(&cost_total(window_costs(state))),
        "learning": learning_summary_json(state),
    })
}

fn costs_json(state: &ShowState) -> Value {
    let calls = window_costs(state);
    let total = cost_total(calls.iter().copied());
    let avg_call_cost_usd = if total.calls == 0 {
        0.0
    } else {
        total.cost_usd / total.calls as f64
    };
    let gates = gate_verdicts(window_events(state));
    let all_time =
        (state.window != ActivityWindow::All).then(|| cost_json(&cost_total(&state.costs)));
    let by_model: Vec<Value> = cost_by_model(&calls)
        .iter()
        .map(|(model, aggregate)| keyed(cost_json(aggregate), "model", model))
        .collect();
    let by_task: Vec<Value> = cost_by_task(&calls)
        .iter()
        .take(12)
        .map(|(task, aggregate)| keyed(cost_json(aggregate), "task", task))
        .collect();
    let by_day: Vec<Value> = cost_by_day(&calls)
        .iter()
        .map(|(day, aggregate)| keyed(cost_json(aggregate), "day", day))
        .collect();
    serde_json::json!({
        "summary": cost_json(&total),
        "avg_call_cost_usd": avg_call_cost_usd,
        "gate_verdicts": gates.verdicts,
        "gate_passed": gates.passed,
        "all_time": all_time,
        "by_model": by_model,
        "by_task": by_task,
        "by_day": by_day,
        "recent_runs": window_runs(state),
    })
}

/// `value` with one more field in front of the rest, for a keyed row.
fn keyed(value: Value, key: &str, name: &str) -> Value {
    let mut row = serde_json::Map::new();
    row.insert(key.into(), name.into());
    if let Value::Object(fields) = value {
        row.extend(fields);
    }
    Value::Object(row)
}

fn knowledge_json(state: &ShowState) -> Value {
    let entries = &state.data.knowledge_entries;
    let mut recent: Vec<_> = entries.iter().collect();
    recent.sort_by_key(|entry| std::cmp::Reverse(entry.created_at));
    let recent: Vec<Value> = recent
        .into_iter()
        .take(12)
        .map(|entry| {
            serde_json::json!({
                "id": entry.id,
                "kind": entry.kind,
                "tier": entry.tier,
                "confidence": entry.confidence,
                "tags": entry.tags,
                "created_at": entry.created_at.to_rfc3339(),
                "preview": entry.content_preview,
            })
        })
        .collect();
    let store = state.layout.root().join("neuro").join("knowledge.jsonl");
    serde_json::json!({
        "store": display_rel(&state.workdir, &store),
        "entries": entries.len(),
        "recent_entries": recent,
    })
}

fn plans_json(state: &ShowState) -> Value {
    let plans: Vec<Value> = state
        .data
        .plans
        .iter()
        .map(|plan| {
            serde_json::json!({
                "id": plan.id,
                "title": plan.title,
                "status": plan_state(plan),
                "task_count": plan.task_count,
                "tasks_done": plan.tasks_done,
                "tasks_failed": plan.tasks_failed,
                "last_error": plan.last_error.as_deref().filter(|error| !error.is_empty()),
            })
        })
        .collect();
    serde_json::json!({ "plans": plans })
}

fn learning_json(state: &ShowState) -> Value {
    let router = &state.data.cascade_router;
    let mut stats: Vec<_> = router.confidence_stats.iter().collect();
    stats.sort_by(|left, right| left.0.cmp(right.0));
    let routing: Vec<Value> = stats
        .into_iter()
        .map(|(model, stats)| {
            serde_json::json!({
                "model": model,
                "trials": stats.trials,
                "successes": stats.successes,
                "success_rate": ratio(stats.successes as usize, stats.trials as usize),
            })
        })
        .collect();
    let experiments: Vec<Value> = state
        .data
        .experiments
        .iter()
        .take(10)
        .map(|experiment| {
            serde_json::json!({
                "id": experiment.experiment_id,
                "status": experiment.status,
                "active_variants": experiment.active_variants,
                "total_trials": experiment.total_trials,
                "winner": experiment.winner_id,
            })
        })
        .collect();
    let gates: Vec<Value> = state
        .data
        .gate_results_page
        .gate_rows
        .iter()
        .take(10)
        .map(|gate| {
            serde_json::json!({
                "gate": gate.gate_name,
                "pass_rate": gate.pass_rate,
                "runs": gate.total_runs,
                "avg_duration_ms": gate.avg_duration_ms,
            })
        })
        .collect();
    let cfactor = state.data.cfactor.as_ref().map(|cfactor| {
        serde_json::json!({
            "overall": cfactor.overall,
            "cost_efficiency": cfactor.components.cost_efficiency,
            "knowledge_growth": cfactor.components.knowledge_growth,
        })
    });
    serde_json::json!({
        "models": router.model_slugs,
        "routing": routing,
        "experiments": experiments,
        "gates": gates,
        "cfactor": cfactor,
    })
}

fn history_json(state: &ShowState) -> Value {
    let recent_turns: Vec<Value> = state
        .data
        .efficiency_events
        .iter()
        .rev()
        .take(12)
        .rev()
        .map(|event| {
            serde_json::json!({
                "timestamp": event.timestamp,
                "plan_id": event.plan_id,
                "task_id": event.task_id,
                "agent_id": event.agent_id,
                "model": event.model,
                "cost_usd": event.cost_usd,
            })
        })
        .collect();
    serde_json::json!({ "recent_turns": recent_turns })
}

fn work_detail_json(state: &ShowState, work_id: &str) -> Result<Value> {
    let Some(item) = state.work_items.iter().find(|item| item.id == work_id) else {
        return Err(unknown_subject(work_id));
    };
    let plan = state
        .data
        .plans
        .iter()
        .find(|plan| plan.id == item.id)
        .map(|plan| {
            serde_json::json!({
                "title": plan.title,
                "task_count": plan.task_count,
                "tasks_done": plan.tasks_done,
                "tasks_failed": plan.tasks_failed,
                "last_error": plan.last_error.as_deref().filter(|error| !error.is_empty()),
            })
        });
    let related = |plan_id: &str, task_id: &str| plan_id == item.id || task_id == item.id;
    let costs = cost_total(
        state
            .costs
            .iter()
            .filter(|call| related(&call.plan_id, &call.task_id)),
    );
    Ok(serde_json::json!({
        "item": work_item_json(state, item),
        "plan": plan,
        "costs": cost_json(&costs),
    }))
}

fn collect_work_items(
    workdir: &Path,
    layout: &RokoLayout,
    data: &DashboardData,
    costs: &[CostRecord],
) -> Vec<WorkItemSummary> {
    let mut items = BTreeMap::<String, WorkItemSummary>::new();
    let plan_costs = cost_by_plan(costs);

    for plan in &data.plans {
        let plan_path = roko_cli::plan::plans_dir(workdir).join(&plan.id);
        items.insert(
            plan.id.clone(),
            WorkItemSummary {
                id: plan.id.clone(),
                kind: String::from("plan"),
                status: plan_state(plan),
                prompt: plan.title.clone(),
                tasks_done: Some(plan.tasks_done),
                tasks_total: Some(plan.task_count),
                cost_usd: plan_costs.get(&plan.id).copied(),
                created: None,
                source: plan_path.clone(),
                modified_ms: path_modified_ms(&plan_path),
            },
        );
    }

    for path in read_json_paths(&layout.root().join("jobs")) {
        if let Some(item) = work_item_from_json_path(&path, "job") {
            items.insert(item.id.clone(), item);
        }
    }

    for path in read_json_paths(&layout.root().join("work")) {
        if let Some(item) = work_item_from_json_path(&path, "work") {
            items.insert(item.id.clone(), item);
        }
    }

    let mut values = items.into_values().collect::<Vec<_>>();
    values.sort_by(|left, right| {
        right
            .modified_ms
            .cmp(&left.modified_ms)
            .then_with(|| left.id.cmp(&right.id))
    });
    values
}

fn work_item_from_json_path(path: &Path, kind: &str) -> Option<WorkItemSummary> {
    let text = fs::read_to_string(path).ok()?;
    let value = serde_json::from_str::<Value>(&text).ok()?;
    let id = value_string(&value, &["id", "work_id", "job_id"])
        .or_else(|| file_stem(path))
        .unwrap_or_else(|| String::from("unknown"));
    let status =
        value_string(&value, &["status", "state"]).unwrap_or_else(|| String::from("recorded"));
    let prompt =
        value_string(&value, &["prompt", "intent", "title", "description"]).unwrap_or_default();
    let tasks_done = value_usize_path(
        &value,
        &[
            &["tasks_completed"][..],
            &["tasks_done"][..],
            &["progress", "done"][..],
            &["cost", "tasks_completed"][..],
        ],
    );
    let tasks_total = value_usize_path(
        &value,
        &[
            &["tasks_total"][..],
            &["task_count"][..],
            &["progress", "total"][..],
            &["cost", "tasks_total"][..],
        ],
    );
    let cost_usd = value_f64_path(
        &value,
        &[
            &["cost_usd"][..],
            &["total_cost_usd"][..],
            &["cost", "total_usd"][..],
            &["cost", "usd"][..],
            &["cost", "total"][..],
            &["cost_summary", "total_usd"][..],
        ],
    );
    let created = value_string(
        &value,
        &["created", "created_at", "started_at", "updated_at"],
    );
    Some(WorkItemSummary {
        id,
        kind: String::from(kind),
        status,
        prompt,
        tasks_done,
        tasks_total,
        cost_usd,
        created,
        source: path.to_path_buf(),
        modified_ms: path_modified_ms(path),
    })
}

fn read_json_paths(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

/// The efficiency events in the `--since` window.
fn window_events(state: &ShowState) -> Vec<&AgentEfficiencyEvent> {
    state
        .data
        .efficiency_events
        .iter()
        .filter(|event| state.window.contains(&event.timestamp))
        .collect()
}

/// The model calls in the `--since` window.
fn window_costs(state: &ShowState) -> Vec<&CostRecord> {
    state
        .costs
        .iter()
        .filter(|call| state.window.contains(&call.timestamp))
        .collect()
}

fn cost_total<'a>(calls: impl IntoIterator<Item = &'a CostRecord>) -> CostAggregate {
    let mut total = CostAggregate::default();
    for call in calls {
        total.record(call);
    }
    total
}

/// The gate verdicts the turns in `events` carry.
fn gate_verdicts(events: Vec<&AgentEfficiencyEvent>) -> GateVerdicts {
    let mut gates = GateVerdicts::default();
    for passed in events.into_iter().filter_map(|event| event.gate_passed) {
        gates.verdicts += 1;
        gates.passed += usize::from(passed);
    }
    gates
}

/// The gate pass rate over the turns that carry a verdict. Most turns carry none (a task's
/// earlier turns, provider failures, ungated runs), so dividing by every turn understates it.
fn format_pass_rate(gates: &GateVerdicts) -> String {
    if gates.verdicts == 0 {
        return String::from("no gate verdicts");
    }
    format!(
        "{} ({} of {} gate verdict(s))",
        term_style::percent(ratio(gates.passed, gates.verdicts)),
        gates.passed,
        gates.verdicts
    )
}

fn no_cost_events(kind: &str, window: ActivityWindow) -> String {
    format!(
        "No {kind} model calls in .roko/learn/costs.jsonl ({}).",
        window.label()
    )
}

fn cost_by_model(calls: &[&CostRecord]) -> BTreeMap<String, CostAggregate> {
    let mut rows = BTreeMap::<String, CostAggregate>::new();
    for call in calls {
        rows.entry(non_empty(&call.model, "unknown"))
            .or_default()
            .record(call);
    }
    rows
}

fn cost_by_task(calls: &[&CostRecord]) -> Vec<(String, CostAggregate)> {
    let mut rows = BTreeMap::<String, CostAggregate>::new();
    for call in calls {
        let task = if call.plan_id.is_empty() {
            non_empty(&call.task_id, "unknown-task")
        } else {
            format!("{}:{}", call.plan_id, non_empty(&call.task_id, "task"))
        };
        rows.entry(task).or_default().record(call);
    }
    let mut rows = rows.into_iter().collect::<Vec<_>>();
    rows.sort_by(|left, right| {
        right
            .1
            .cost_usd
            .partial_cmp(&left.1.cost_usd)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.0.cmp(&right.0))
    });
    rows
}

fn cost_by_day(calls: &[&CostRecord]) -> BTreeMap<String, CostAggregate> {
    let mut rows = BTreeMap::<String, CostAggregate>::new();
    for call in calls {
        // The call's UTC date. A timestamp that does not parse is undated,
        // never cut at a byte offset, which panics inside a multi-byte char.
        let day = match event_time(&call.timestamp) {
            Some(time) => time.format("%Y-%m-%d").to_string(),
            None => String::from("undated"),
        };
        rows.entry(day).or_default().record(call);
    }
    rows
}

/// What each plan's model calls cost, from the cost ledger.
fn cost_by_plan(costs: &[CostRecord]) -> HashMap<String, f64> {
    let mut rows = HashMap::<String, f64>::new();
    for call in costs {
        if !call.plan_id.is_empty() {
            *rows.entry(call.plan_id.clone()).or_default() += call.cost_usd;
        }
    }
    rows
}

#[derive(Debug)]
struct AgentRow {
    id: String,
    summary: String,
}

/// The agents an activity view lists, and how many it leaves out.
#[derive(Debug, Default)]
struct AgentRows {
    /// Agents in the durable Runner projection, then agents whose last efficiency event is in
    /// the window, most recently active first.
    rows: Vec<AgentRow>,
    /// Agents whose last efficiency event is before the window.
    stale: usize,
}

fn agent_rows(state: &ShowState) -> AgentRows {
    agent_rows_in_window(
        &state.data.agents,
        &state.data.efficiency_events,
        state.window,
    )
}

fn agent_rows_in_window(
    agents: &[AgentSummary],
    events: &[AgentEfficiencyEvent],
    window: ActivityWindow,
) -> AgentRows {
    let mut projected = BTreeMap::<String, AgentRow>::new();
    for agent in agents {
        let scope = agent.plan_id.as_deref().unwrap_or("workspace");
        projected.insert(
            agent.id.clone(),
            AgentRow {
                id: agent.id.clone(),
                summary: format!("{} | {} | {}", agent.label, agent.status, scope),
            },
        );
    }

    // Each other agent's most recent event; of two with the same time, the later line wins.
    let mut latest = BTreeMap::<&str, (Option<DateTime<Utc>>, &AgentEfficiencyEvent)>::new();
    for event in events {
        if projected.contains_key(event.agent_id.as_str()) {
            continue;
        }
        let time = event_time(&event.timestamp);
        let entry = latest
            .entry(event.agent_id.as_str())
            .or_insert((time, event));
        if time >= entry.0 {
            *entry = (time, event);
        }
    }

    let mut active = Vec::new();
    let mut stale = 0;
    for (agent_id, (time, event)) in latest {
        if !window.includes(time) {
            stale += 1;
            continue;
        }
        let row = AgentRow {
            id: agent_id.to_string(),
            summary: format!(
                "{} | {} | {} | last {}",
                non_empty(&event.role, "agent"),
                non_empty(&event.model, "unknown-model"),
                non_empty(&event.plan_id, "workspace"),
                non_empty(&event.timestamp, "unknown-time")
            ),
        };
        active.push((time, row));
    }
    // `latest` iterates in id order and the sort is stable, so equal times stay in id order.
    active.sort_by_key(|(time, _)| std::cmp::Reverse(*time));

    AgentRows {
        rows: projected
            .into_values()
            .chain(active.into_iter().map(|(_, row)| row))
            .collect(),
        stale,
    }
}

/// Count the agents the window leaves out, so they are hidden rather than lost.
fn push_stale_agents(out: &mut String, agents: &AgentRows, window: ActivityWindow) {
    if agents.stale > 0 {
        push_empty(
            out,
            &format!(
                "{} older agent(s) hidden (no activity {}); use --since all to list them.",
                agents.stale,
                window.label()
            ),
        );
    }
}

fn push_learning_summary(state: &ShowState, out: &mut String) {
    let router = &state.data.cascade_router;
    let mut trials = 0usize;
    let mut successes = 0usize;
    for stats in router.confidence_stats.values() {
        trials += stats.trials as usize;
        successes += stats.successes as usize;
    }
    push_kv(
        out,
        "routing confidence",
        &term_style::percent(ratio(successes, trials)),
    );
    push_kv(out, "routing trials", &trials.to_string());
    push_kv(
        out,
        "experiments",
        &state.data.experiments.len().to_string(),
    );
    if let Some(cfactor) = &state.data.cfactor {
        push_kv(out, "c-factor", &format!("{:.2}", cfactor.overall));
    } else {
        push_kv(out, "c-factor", "no snapshots");
    }
}

fn push_work_item_row(out: &mut String, item: &WorkItemSummary) {
    let tasks = match (item.tasks_done, item.tasks_total) {
        (Some(done), Some(total)) => format!(" | tasks {done}/{total}"),
        _ => String::new(),
    };
    let cost = item
        .cost_usd
        .map(|cost| format!(" | {}", term_style::money(cost)))
        .unwrap_or_default();
    let prompt = if item.prompt.is_empty() {
        String::new()
    } else {
        format!(" | {}", term_style::truncate(&item.prompt, 64))
    };
    push_kv(
        out,
        &item.id,
        &format!("{} | {}{}{}{}", item.status, item.kind, tasks, cost, prompt),
    );
}

fn header(state: &ShowState, title: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "roko show {title}");
    let _ = writeln!(out, "workspace: {}", state.workdir.display());
    let _ = writeln!(out, "state: {}", state.layout.root().display());
    out
}

/// The header line naming the `--since` window of an activity view.
fn push_window(out: &mut String, window: ActivityWindow) {
    let _ = writeln!(out, "window: {}", window.label());
}

fn push_section(out: &mut String, title: &str) {
    let _ = writeln!(out);
    let _ = writeln!(out, "{}", title.to_ascii_uppercase());
}

fn push_kv(out: &mut String, key: &str, value: &str) {
    let _ = writeln!(out, "  {:<22} {}", term_style::truncate(key, 22), value);
}

fn push_empty(out: &mut String, message: &str) {
    let _ = writeln!(out, "  {message}");
}

/// How `plan` stands: the stop its Graph checkpoint records, when it
/// stopped short (interrupted, cancelled) or ran unverified, else what its
/// task counts say (bug-df0e79).
fn plan_state(plan: &roko_cli::plan::PlanSummary) -> String {
    ["interrupted", "cancelled", "unverified"]
        .into_iter()
        .find(|state| plan.status.starts_with(state))
        .map_or_else(
            || plan_status(plan.completed, plan.tasks_done, plan.tasks_failed),
            str::to_string,
        )
}

fn plan_status(completed: bool, tasks_done: usize, tasks_failed: usize) -> String {
    if completed {
        String::from("done")
    } else if tasks_failed > 0 {
        String::from("failed")
    } else if tasks_done > 0 {
        String::from("running")
    } else {
        String::from("pending")
    }
}

fn display_rel(workdir: &Path, path: &Path) -> String {
    path.strip_prefix(workdir)
        .unwrap_or(path)
        .display()
        .to_string()
}

fn path_modified_ms(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or_default()
}

fn file_stem(path: &Path) -> Option<String> {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .map(ToOwned::to_owned)
}

fn value_string(value: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        let Some(found) = value.get(*key) else {
            continue;
        };
        if let Some(text) = found.as_str().filter(|text| !text.trim().is_empty()) {
            return Some(text.to_string());
        }
        if found.is_number() || found.is_boolean() {
            return Some(found.to_string());
        }
    }
    None
}

fn value_usize_path(value: &Value, paths: &[&[&str]]) -> Option<usize> {
    value_number_path(value, paths).and_then(|number| {
        if number >= 0.0 {
            Some(number as usize)
        } else {
            None
        }
    })
}

fn value_f64_path(value: &Value, paths: &[&[&str]]) -> Option<f64> {
    value_number_path(value, paths)
}

fn value_number_path(value: &Value, paths: &[&[&str]]) -> Option<f64> {
    for path in paths {
        let mut current = value;
        let mut missing = false;
        for key in *path {
            if let Some(next) = current.get(*key) {
                current = next;
            } else {
                missing = true;
                break;
            }
        }
        if missing {
            continue;
        }
        if let Some(number) = current.as_f64() {
            return Some(number);
        }
        if let Some(text) = current.as_str()
            && let Ok(number) = text.parse::<f64>()
        {
            return Some(number);
        }
    }
    None
}

fn ratio(numerator: usize, denominator: usize) -> f64 {
    if denominator == 0 {
        0.0
    } else {
        numerator as f64 / denominator as f64
    }
}

fn non_empty(value: &str, fallback: &str) -> String {
    if value.trim().is_empty() {
        fallback.to_string()
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CLI-06: `--follow` and `--dashboard` refuse what they would drop (a
    /// subject, `--since`, each other), and `--serve-url` needs `--follow`.
    #[test]
    fn follow_refuses_what_it_would_drop() {
        use clap::error::ErrorKind;

        for args in [
            &["roko", "show", "costs", "--follow"][..],
            &["roko", "show", "--follow", "--since", "1d"][..],
            &["roko", "show", "agents", "--dashboard"][..],
            &["roko", "show", "--dashboard", "--since", "all"][..],
            &["roko", "show", "--follow", "--dashboard"][..],
            &["roko", "show", "--serve-url", "http://127.0.0.1:9"][..],
        ] {
            let error = crate::Cli::try_parse_from(args).expect_err("a usage error");
            assert!(
                matches!(
                    error.kind(),
                    ErrorKind::ArgumentConflict | ErrorKind::MissingRequiredArgument
                ),
                "{args:?}: {error}"
            );
        }
        for args in [
            &["roko", "show", "--follow"][..],
            &["roko", "show", "-f", "--serve-url", "http://127.0.0.1:9"][..],
            &["roko", "show", "costs", "--since", "1d"][..],
            &["roko", "show", "--dashboard"][..],
        ] {
            crate::Cli::try_parse_from(args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        }
    }

    /// CLI-06: `--follow` sends this workspace's launch token to the
    /// workspace's own serve only, never to a server `--serve-url` names or
    /// to the default URL when no serve of the workspace answered.
    #[test]
    fn follow_sends_the_launch_token_only_to_the_workspace_serve() {
        let workdir = tempfile::tempdir().unwrap();
        let runtime = RokoLayout::for_project(workdir.path()).runtime_dir();
        fs::create_dir_all(&runtime).unwrap();
        fs::write(runtime.join("serve.token"), "launch-token\n").unwrap();
        let sends_token = |url: &str, served: Option<&str>| {
            follow_credentials(url, served, workdir.path())
                .iter()
                .any(|headers| {
                    headers
                        .get(reqwest::header::AUTHORIZATION)
                        .and_then(|value| value.to_str().ok())
                        == Some("Bearer launch-token")
                })
        };

        let served = Some("http://127.0.0.1:7001/");
        assert!(sends_token("http://127.0.0.1:7001", served));
        assert!(!sends_token("https://serve.example.com", served));
        assert!(!sends_token(roko_cli::DEFAULT_SERVE_URL, None));
    }

    /// bug-df0e79: `show plans` says the stop a plan's checkpoint records,
    /// interrupted with a task passed included, not a state its task counts
    /// guess.
    #[test]
    fn a_plans_state_is_the_stop_its_checkpoint_records() {
        let plan = |status: &str, tasks_done: usize, completed: bool| roko_cli::plan::PlanSummary {
            id: "p".into(),
            title: "p".into(),
            task_count: 2,
            task_ids: Vec::new(),
            tasks_done,
            tasks_failed: 0,
            completed,
            status: status.into(),
            superseded_by: None,
            fixture: false,
            old_format: false,
            last_error: None,
            group: None,
        };
        assert_eq!(
            plan_state(&plan("interrupted (3s ago)", 1, false)),
            "interrupted"
        );
        assert_eq!(
            plan_state(&plan("cancelled (1m ago)", 1, false)),
            "cancelled"
        );
        assert_eq!(plan_state(&plan("running", 1, false)), "running");
        assert_eq!(plan_state(&plan("ready", 0, false)), "pending");
        assert_eq!(plan_state(&plan("done (1m ago)", 2, true)), "done");
    }

    fn at(text: &str) -> DateTime<Utc> {
        event_time(text).expect("an RFC 3339 test time")
    }

    fn since(text: &str) -> ActivityWindow {
        ActivityWindow::Since(at(text))
    }

    fn efficiency_event(agent_id: &str, timestamp: &str) -> AgentEfficiencyEvent {
        AgentEfficiencyEvent {
            agent_id: agent_id.to_string(),
            role: String::from("implementer"),
            model: String::from("claude-sonnet-4-6"),
            plan_id: String::from("plan-a"),
            task_id: String::from("T01"),
            timestamp: timestamp.to_string(),
            ..AgentEfficiencyEvent::default()
        }
    }

    fn live_agent(id: &str) -> AgentSummary {
        AgentSummary {
            id: id.to_string(),
            label: id.to_string(),
            plan_id: Some(String::from("plan-a")),
            status: String::from("agent_running"),
        }
    }

    fn row_ids(agents: &AgentRows) -> Vec<&str> {
        agents.rows.iter().map(|row| row.id.as_str()).collect()
    }

    fn show_state(
        events: &[AgentEfficiencyEvent],
        costs: &[CostRecord],
        window: ActivityWindow,
    ) -> ShowState {
        let mut data = DashboardData::default();
        data.efficiency_events = events.to_vec();
        ShowState {
            workdir: PathBuf::from("/workspace"),
            layout: RokoLayout::for_project("/workspace"),
            data,
            work_items: Vec::new(),
            window,
            costs: costs.to_vec(),
            runs: Vec::new(),
        }
    }

    /// One model call's row in the cost ledger, for plan-a's T01.
    fn call(cost_usd: f64, timestamp: &str) -> CostRecord {
        serde_json::from_value(serde_json::json!({
            "timestamp": timestamp,
            "model": "claude-sonnet-4-6",
            "provider": "anthropic",
            "role": "implementer",
            "plan_id": "plan-a",
            "task_id": "T01",
            "complexity_band": "",
            "input_tokens": 0,
            "output_tokens": 0,
            "cached_tokens": 0,
            "cost_usd": cost_usd,
            "duration_ms": 0,
            "success": true,
            "session_id": "",
        }))
        .expect("a cost row")
    }

    /// One `push_kv` line, as the views print it.
    fn kv(key: &str, value: &str) -> String {
        let mut out = String::new();
        push_kv(&mut out, key, value);
        out
    }

    /// find-765147: `roko show costs` reads spend where `roko status` does, the cost ledger,
    /// one row per model call, within the `--since` window; gate verdicts still come from the
    /// efficiency log's turns.
    #[test]
    fn show_costs_excludes_calls_outside_window() {
        let now = at("2026-10-01T12:00:00Z");
        let window = ActivityWindow::parse(None, now).expect("default");
        let events = [
            AgentEfficiencyEvent {
                gate_passed: Some(false),
                ..efficiency_event("H11:12", "2026-05-10T09:00:00+00:00")
            },
            // A task's earlier turn carries no verdict, so it leaves the pass rate alone.
            efficiency_event("T02:1", "2026-09-30T09:00:00+00:00"),
            AgentEfficiencyEvent {
                gate_passed: Some(true),
                ..efficiency_event("T02:1", "2026-09-30T10:00:00+00:00")
            },
        ];
        let costs = [
            call(100.0, "2026-05-10T09:00:00+00:00"),
            call(0.75, "2026-09-30T09:00:00+00:00"),
            call(0.25, "2026-09-30T10:00:00+00:00"),
        ];

        let shown = render_costs(&show_state(&events, &costs, window));
        assert!(
            shown.contains("window: since 2026-09-24 12:00 UTC\n"),
            "{shown}"
        );
        for (key, value) in [
            ("calls", "2"),
            ("total cost", "$1.00"),
            ("gate pass rate", "100.0% (1 of 1 gate verdict(s))"),
            ("all time", "$101.00 across 3 call(s)"),
            ("plan-a:T01", "$1.00 | 2 call(s)"),
            ("2026-09-30", "$1.00 | 2 call(s)"),
        ] {
            assert!(shown.contains(&kv(key, value)), "{key}: {shown}");
        }
        assert!(!shown.contains("2026-05-10"), "{shown}");
        let overview = render_overview(&show_state(&events, &costs, window));
        assert!(
            overview.contains(&kv("total", "$1.00 across 2 call(s)")),
            "{overview}"
        );

        let shown = render_costs(&show_state(&events, &costs, ActivityWindow::All));
        for (key, value) in [
            ("calls", "3"),
            ("total cost", "$101.00"),
            ("gate pass rate", "50.0% (1 of 2 gate verdict(s))"),
            ("2026-05-10", "$100.00 | 1 call(s)"),
        ] {
            assert!(shown.contains(&kv(key, value)), "{key}: {shown}");
        }
        assert!(!shown.contains("all time  "), "{shown}");
    }

    /// find-765147: `roko show costs` lists the runs `roko status` lists
    /// ([`roko_cli::status_view::collect`]), newest first, each with the SPENT `roko status`
    /// and `roko plan status` read, within the `--since` window.
    #[test]
    fn show_costs_lists_the_runs_status_lists() {
        use roko_cli::status_view::RunState;

        let run = |plan_id: &str, at: &str, state, tasks, spent_usd| RunEntry {
            plan_id: plan_id.to_string(),
            name: plan_id.to_string(),
            state,
            at_ms: at_ms(at),
            tasks,
            spent_usd,
            priced_as: Vec::new(),
            dir: format!("plans/{plan_id}"),
            merge_command: None,
        };
        let mut state = show_state(&[], &[], ActivityWindow::All);
        state.runs = vec![
            run(
                "plan-new",
                "2026-10-01T09:30:00Z",
                RunState::Running,
                (1, 3),
                0.84,
            ),
            run(
                "plan-old",
                "2026-09-30T08:00:00Z",
                RunState::Passed,
                (2, 2),
                0.25,
            ),
        ];

        let shown = render_costs(&state);
        let newest = kv(
            "2026-10-01 09:30",
            "plan-new | running | 1/3 task(s) passed | $0.84",
        );
        let (Some(new_at), Some(old_at)) = (shown.find(&newest), shown.find("plan-old")) else {
            panic!("both runs are listed: {shown}");
        };
        assert!(new_at < old_at, "newest first: {shown}");
        let json = render_json(&state, ShowTarget::parse(Some("costs".to_string()))).expect("json");
        assert_eq!(json["recent_runs"][0]["spent_usd"], 0.84);

        state.window = since("2026-10-01T00:00:00Z");
        let recent = render_costs(&state);
        assert!(recent.contains("plan-new"), "{recent}");
        assert!(!recent.contains("plan-old"), "{recent}");
    }

    fn at_ms(text: &str) -> i64 {
        at(text).timestamp_millis()
    }

    #[test]
    fn show_since_parses_spans_dates_times_and_all() {
        let now = at("2026-10-01T12:00:00Z");
        let parse = |value| ActivityWindow::parse(Some(value), now).expect(value);
        assert_eq!(
            ActivityWindow::parse(None, now).expect("default"),
            since("2026-09-24T12:00:00Z")
        );
        assert_eq!(parse("all"), ActivityWindow::All);
        assert_eq!(parse("24h"), since("2026-09-30T12:00:00Z"));
        assert_eq!(parse("2w"), since("2026-09-17T12:00:00Z"));
        assert_eq!(parse("2026-09-29"), since("2026-09-29T00:00:00Z"));
        assert_eq!(
            parse("2026-09-29T06:30:00+02:00"),
            since("2026-09-29T04:30:00Z")
        );
        for bad in ["yesterday", "0d", "-7d", "7y", ""] {
            assert!(ActivityWindow::parse(Some(bad), now).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn show_agents_marks_or_omits_stale_agents() {
        let now = at("2026-10-01T12:00:00Z");
        let window = ActivityWindow::parse(None, now).expect("default");
        let live = [live_agent("live-agent")];
        let events = [
            efficiency_event("H11:12", "2026-05-10T09:00:00+00:00"),
            efficiency_event("T02:1", "2026-09-29T08:00:00+00:00"),
            efficiency_event("T02:1", "2026-09-30T10:00:00+00:00"),
            // An older event later in the file does not replace the latest one.
            efficiency_event("T02:1", "2026-09-28T07:00:00+00:00"),
            efficiency_event("undated", ""),
        ];

        let agents = agent_rows_in_window(&live, &events, window);
        assert_eq!(row_ids(&agents), ["live-agent", "T02:1"]);
        let summary = &agents.rows[1].summary;
        assert!(
            summary.ends_with("| last 2026-09-30T10:00:00+00:00"),
            "{summary}"
        );
        assert_eq!(agents.stale, 2, "the May and undated agents");
        let mut out = String::new();
        push_stale_agents(&mut out, &agents, window);
        assert!(
            out.contains("2 older agent(s) hidden (no activity since 2026-09-24 12:00 UTC)"),
            "{out}"
        );

        let everything = agent_rows_in_window(&live, &events, ActivityWindow::All);
        assert_eq!(
            row_ids(&everything),
            ["live-agent", "T02:1", "H11:12", "undated"]
        );
        assert_eq!(everything.stale, 0);
    }

    #[test]
    fn show_json_renders_every_subject_over_the_window() {
        let now = at("2026-10-01T12:00:00Z");
        let window = ActivityWindow::parse(None, now).expect("default");
        let events = [
            AgentEfficiencyEvent {
                cost_usd: 100.0,
                ..efficiency_event("H11:12", "2026-05-10T09:00:00+00:00")
            },
            AgentEfficiencyEvent {
                cost_usd: 0.25,
                input_tokens: 400,
                output_tokens: 100,
                gate_passed: Some(true),
                ..efficiency_event("T02:1", "2026-09-30T10:00:00+00:00")
            },
        ];
        let calls = [
            call(100.0, "2026-05-10T09:00:00+00:00"),
            CostRecord {
                input_tokens: 400,
                output_tokens: 100,
                ..call(0.25, "2026-09-30T10:00:00+00:00")
            },
        ];
        let state = show_state(&events, &calls, window);
        let json = |subject: &str| {
            render_json(&state, ShowTarget::parse(Some(subject.to_string()))).expect(subject)
        };

        let costs = json("costs");
        assert_eq!(costs["subject"], "costs");
        assert_eq!(costs["workdir"], "/workspace");
        assert_eq!(costs["window"]["since"], "2026-09-24T12:00:00+00:00");
        assert_eq!(costs["summary"]["calls"], 1);
        assert_eq!(costs["summary"]["cost_usd"], 0.25);
        assert_eq!(costs["gate_passed"], 1);
        assert_eq!(costs["all_time"]["calls"], 2);
        assert_eq!(costs["by_model"][0]["model"], "claude-sonnet-4-6");
        assert_eq!(costs["by_task"][0]["task"], "plan-a:T01");
        assert_eq!(costs["by_day"][0]["day"], "2026-09-30");

        let overview = json("overview");
        assert_eq!(overview["costs"]["input_tokens"], 400);
        assert_eq!(overview["agents"][0]["id"], "T02:1");
        assert_eq!(overview["stale_agents_hidden"], 1);

        let agents = json("agents");
        assert_eq!(agents["agents"].as_array().map(Vec::len), Some(1));

        for (subject, key) in [
            ("knowledge", "entries"),
            ("plans", "plans"),
            ("learning", "routing"),
            ("history", "recent_turns"),
        ] {
            let value = json(subject);
            assert_eq!(value["subject"], subject);
            assert!(value.get(key).is_some(), "{subject}: {value}");
        }
        assert_eq!(json("history")["recent_turns"][1]["cost_usd"], 0.25);

        let all = render_json(
            &show_state(&events, &calls, ActivityWindow::All),
            ShowTarget::parse(None),
        )
        .expect("overview");
        assert_eq!(all["window"]["since"], Value::Null);
        assert_eq!(all["costs"]["calls"], 2);
    }

    #[test]
    fn show_json_rejects_an_unknown_work_id() {
        let state = show_state(&[], &[], ActivityWindow::All);
        let error = render_json(&state, ShowTarget::WorkId(String::from("nope")))
            .expect_err("no such work item");
        assert!(
            error
                .to_string()
                .contains("`nope` is not a recognised subject")
        );
        // find-d93b6c: an unknown subject is the answer (exit 1).
        let failure = error
            .downcast_ref::<roko_cli::cli_output::CommandFailure>()
            .expect("a CommandFailure");
        assert_eq!(failure.exit_code(), roko_cli::exit_codes::EXIT_FAILURE);
    }

    #[test]
    fn cost_by_day_never_slices_a_timestamp_by_bytes() {
        let calls = [
            call(0.0, "2026-09-30T10:00:00+00:00"),
            // Late on the 30th west of UTC is the 1st in UTC.
            call(0.0, "2026-09-30T23:30:00-02:00"),
            // A two-byte character across byte 10 used to panic the slice.
            call(0.0, "2026-09-3éT10:00:00Z"),
            call(0.0, ""),
        ];
        let refs: Vec<&CostRecord> = calls.iter().collect();
        let by_date = cost_by_day(&refs);
        let calls_by_day: Vec<(&str, usize)> = by_date
            .iter()
            .map(|(day, aggregate)| (day.as_str(), aggregate.calls))
            .collect();
        assert_eq!(
            calls_by_day,
            [("2026-09-30", 1), ("2026-10-01", 1), ("undated", 2)]
        );
    }
}
