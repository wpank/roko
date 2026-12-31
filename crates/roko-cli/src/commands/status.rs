//! `roko status`: what is running, how the last runs ended, what they spent and the one thing to
//! do next ([`roko_cli::status_view`], gap-7a3f11), and with `--details` (or `--cfactor`) roko's
//! internals below it.
//!
//! One report feeds both views. The text view renders it and `--json` serializes the same values,
//! so a script, the portal or an agent sees by JSON what a person sees: the summary is
//! [`roko_cli::status_view::WorkspaceStatus`] with its Next command, and the internals are
//! [`StatusDetails`], collected once. Nothing in the JSON is computed for it alone, and nothing is
//! spliced into it by hand. The text lists the newest runs and counts the rest, so it reads only
//! those in full (PERF-06); `--json` lists every run. `--quick` (three lines of setup health) is a
//! separate mode with its own report, [`QuickStatus`], under the same rule.
//!
//! It only reads, `--cfactor` included: the C-Factor it shows is computed now and not recorded,
//! so the view holds the shared lock, the one readers take (CLI-05).

use crate::*;
use roko_cli::status::{StatusDiagnostic, unpriced_calls_summary};
use roko_cli::status_view::{self, StatusReport};
use roko_learn::efficiency::RoleCostProfile;
use roko_learn::runtime_feedback::compute_cfactor_snapshot;
use serde::Serialize;

/// `roko status`'s options, as clap parses them.
#[derive(Debug, clap::Args)]
pub(crate) struct StatusArgs {
    /// Print a compact 3-line health summary (provider, learning state, workspace).
    #[arg(long, conflicts_with_all = ["cfactor", "details"])]
    pub(crate) quick: bool,
    /// Compute the C-Factor now and show it with its last week's trend, below the internals;
    /// nothing is recorded.
    #[arg(long)]
    pub(crate) cfactor: bool,
    /// Print roko's internals too: signal counts, efficiency events by
    /// role, prompt experiments, adaptive gate thresholds, and cost by
    /// model and plan.
    #[arg(long)]
    pub(crate) details: bool,
}

pub(crate) async fn cmd_status(cli: &Cli, args: StatusArgs) -> Result<i32> {
    let StatusArgs {
        quick,
        cfactor,
        details,
    } = args;
    let workdir = resolve_workdir(cli);

    // A shared lock: status reads beside other readers, and waits or fails while an
    // exclusive writer holds the workspace.
    let _lock = roko_cli::workspace_lock::acquire_workspace_lock_shared(
        roko_fs::RokoLayout::for_project(&workdir).root(),
    )?;

    if quick {
        let quick = QuickStatus::collect(&workdir);
        if cli.json {
            println!("{}", serde_json::to_string(&quick)?);
        } else {
            for line in quick.lines() {
                println!("{line}");
            }
        }
        return Ok(if quick.healthy {
            EXIT_SUCCESS
        } else {
            EXIT_FAILURE
        });
    }

    // `--json` lists every run; the text lists the newest and counts the rest.
    let status = if cli.json {
        status_view::collect(&workdir).await
    } else {
        status_view::collect_shown(&workdir).await
    };
    let details = if details || cfactor {
        Some(collect_details(&workdir, cfactor).await?)
    } else {
        None
    };
    if cli.json {
        let report = StatusReport::new(&status, details.as_ref());
        println!("{}", serde_json::to_string(&report)?);
        return Ok(EXIT_SUCCESS);
    }
    let style = roko_cli::term_style::Style::stdout();
    for line in status_view::lines(&status, style, chrono::Utc::now().timestamp_millis()) {
        println!("{line}");
    }
    if let Some(details) = &details {
        println!();
        for line in details.lines() {
            println!("{line}");
        }
    }
    Ok(EXIT_SUCCESS)
}

/// `roko status --quick`: setup health, with no substrate read. The text gives one line each to
/// the provider roko would use, its learning state and the workspace; `--json` gives the same
/// values. It is not healthy, and the command exits 1, when no provider is set up or the
/// workspace has no `roko.toml`.
#[derive(Debug, Serialize)]
struct QuickStatus {
    /// The provider roko found, by its label; `None` when none is set up.
    provider: Option<String>,
    /// Whether the cascade router has data: roko has learned from a run.
    learning: bool,
    /// The workspace.
    workspace: PathBuf,
    /// Whether the workspace has a `roko.toml`.
    roko_toml: bool,
    /// A provider is set up and the workspace has a `roko.toml`.
    healthy: bool,
}

impl QuickStatus {
    fn collect(workdir: &Path) -> Self {
        let provider = match roko_cli::auth_detect::detect_auth_from_config(workdir) {
            roko_cli::auth_detect::AuthMethod::NeedsSetup => None,
            other => Some(other.label()),
        };
        let roko_toml = workdir.join("roko.toml").exists();
        Self {
            learning: roko_fs::RokoLayout::for_project(workdir)
                .cascade_router_path()
                .exists(),
            workspace: workdir.to_path_buf(),
            healthy: provider.is_some() && roko_toml,
            provider,
            roko_toml,
        }
    }

    /// The three lines the text prints.
    fn lines(&self) -> [String; 3] {
        [
            self.provider.as_ref().map_or_else(
                || "provider:   NONE — run `roko config providers available`".to_string(),
                |label| format!("provider:   {label}"),
            ),
            if self.learning {
                "learning:   active (cascade router data present)"
            } else {
                "learning:   no data yet"
            }
            .to_string(),
            if self.roko_toml {
                format!("workspace:  {}", self.workspace.display())
            } else {
                "workspace:  no roko.toml — run `roko init`".to_string()
            },
        ]
    }
}

/// roko's internals, as `roko status --details` prints them and `roko status --json --details`
/// carries them under `details`.
#[derive(Debug, Serialize)]
struct StatusDetails {
    /// Signals in the kernel substrate (`.roko/signals.jsonl`), by kind. `roko serve` writes
    /// them; plan runs do not.
    signal_counts: BTreeMap<String, usize>,
    /// Per-turn efficiency events (`.roko/learn/efficiency.jsonl`), which plan runs write.
    efficiency_events: usize,
    /// Those events' cost and pass rate, per role.
    efficiency_by_role: Vec<RoleCostProfile>,
    /// Agent pid files under `.roko/runtime/`.
    agent_pids: usize,
    /// The newest run (`.roko/events.jsonl`) or episode on record, whichever is newer.
    latest: Option<Latest>,
    /// Episodes on record: the substrate's, else `.roko/episodes.jsonl`'s.
    episodes: usize,
    /// Gate verdicts: the latest run's when it is the newest record and counted any, else the
    /// substrate's, else the efficiency log's gate results.
    gates: GateCounts,
    /// Prompt experiments (`.roko/learn/experiments.json`).
    experiments: ExperimentCounts,
    /// The adaptive gate thresholds, one per rung, with `[gates]` applied as plan runs apply it.
    gate_thresholds: Vec<RungThreshold>,
    /// Spend from `.roko/learn/costs.jsonl`.
    costs: CostDetails,
    /// The C-Factor, computed now and not recorded, with `--cfactor`.
    #[serde(skip_serializing_if = "Option::is_none")]
    cfactor: Option<CFactorDetails>,
    /// What could not be read.
    diagnostics: Vec<StatusDiagnostic>,
}

/// The newest run or episode on record.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Latest {
    /// The newest `run.started` or `run.completed` line of `.roko/events.jsonl`.
    Run {
        run_id: Option<String>,
        at_ms: u64,
        passed: Option<bool>,
        tasks_total: Option<usize>,
        tasks_completed: Option<usize>,
        tasks_failed: Option<usize>,
    },
    /// The newest episode: the substrate's (with its gate tags), else the episode log's.
    Episode {
        id: Option<String>,
        passed: Option<bool>,
        gates_passed: Option<usize>,
        gates_failed: Option<usize>,
    },
}

#[derive(Debug, Default, Serialize)]
struct GateCounts {
    pass: usize,
    fail: usize,
}

#[derive(Debug, Serialize)]
struct ExperimentCounts {
    running: usize,
    concluded: usize,
}

/// One rung's adaptive threshold.
#[derive(Debug, Serialize)]
struct RungThreshold {
    rung: u32,
    pass_rate: f64,
    retries: u32,
    observations: u64,
    skip: bool,
}

/// What the costs log says.
#[derive(Debug, Default, Serialize)]
struct CostDetails {
    /// Everything recorded; `None` when there is no costs log.
    total_usd: Option<f64>,
    /// The part of the total priced from estimated usage (gap-288e38).
    estimated_usd: Option<f64>,
    /// The part of the total counted at the fallback rate, for models with
    /// no price (`priced_as`, gap-fc9855).
    fallback_usd: Option<f64>,
    /// Calls whose cost is unknown, which the total leaves out (backlog 2109, gap-2bec05).
    unpriced_calls: Option<usize>,
    /// Spent on the current UTC day.
    today_usd: Option<f64>,
    by_model: BTreeMap<String, f64>,
    by_plan: BTreeMap<String, f64>,
}

#[derive(Debug, Serialize)]
struct CFactorDetails {
    #[serde(flatten)]
    snapshot: roko_learn::cfactor::CFactor,
    /// The arrow of the last week's movement.
    trend: &'static str,
}

impl StatusDetails {
    /// The lines `roko status --details` prints below the summary.
    fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.push_signal_counts(&mut out);
        out.push(String::new());
        out.push(format!("workspace: {} agent pid(s)", self.agent_pids));
        out.push(String::new());
        self.push_latest(&mut out);
        if self.episodes > 0 {
            out.push(format!("episodes: {}", self.episodes));
        }
        out.push(format!(
            "gate verdicts: {} pass / {} fail",
            self.gates.pass, self.gates.fail
        ));
        self.push_learning(&mut out);
        self.push_costs(&mut out);
        self.push_cfactor(&mut out);
        for diagnostic in &self.diagnostics {
            out.push(format!(
                "warning: {}: {}",
                diagnostic.source, diagnostic.message
            ));
        }
        out
    }

    /// The signal log's counts by kind, or the efficiency events when the
    /// substrate is empty.
    fn push_signal_counts(&self, out: &mut Vec<String>) {
        let signals: usize = self.signal_counts.values().sum();
        if signals == 0 && self.efficiency_events > 0 {
            out.push(format!(
                "activity: {} efficiency event(s) recorded (signal substrate empty)",
                self.efficiency_events
            ));
        } else {
            out.push(format!("signal counts ({signals} total):"));
            if self.signal_counts.is_empty() {
                out.push("  (empty)".to_string());
            }
            for (kind, n) in &self.signal_counts {
                out.push(format!("  {kind:<24} {n}"));
            }
            if self.efficiency_events > 0 {
                out.push(format!(
                    "  {:<24} {}",
                    "efficiency_events", self.efficiency_events
                ));
            }
        }
    }

    /// The most recent run, or episode.
    fn push_latest(&self, out: &mut Vec<String>) {
        let passed =
            |passed: Option<bool>| passed.map_or_else(|| "?".to_string(), |p| p.to_string());
        match &self.latest {
            Some(Latest::Run {
                run_id,
                passed: run_passed,
                tasks_total,
                tasks_completed,
                tasks_failed,
                ..
            }) => {
                out.push(format!(
                    "most recent run: {} (passed={})",
                    run_id.as_deref().unwrap_or("?"),
                    passed(*run_passed)
                ));
                if let (Some(done), Some(total)) = (tasks_completed, tasks_total) {
                    out.push(format!(
                        "  tasks completed={done} total={total} failed={}",
                        tasks_failed.unwrap_or(0)
                    ));
                }
            }
            Some(Latest::Episode {
                id,
                passed: episode_passed,
                gates_passed,
                gates_failed,
            }) => {
                out.push(format!(
                    "most recent episode: {} (passed={})",
                    id.as_deref().unwrap_or("?"),
                    passed(*episode_passed)
                ));
                if let (Some(gates_passed), Some(gates_failed)) = (gates_passed, gates_failed) {
                    out.push(format!(
                        "  gates passed={gates_passed} failed={gates_failed}"
                    ));
                }
            }
            None => out.push("most recent episode: (none)".to_string()),
        }
    }

    /// The efficiency events by role, the prompt experiments and the
    /// adaptive gate thresholds, each when there are any.
    fn push_learning(&self, out: &mut Vec<String>) {
        if self.efficiency_events > 0 {
            out.push(String::new());
            out.push(format!(
                "efficiency events: {} total",
                self.efficiency_events
            ));
            out.extend(efficiency_role_lines(&self.efficiency_by_role));
        }

        let ExperimentCounts { running, concluded } = self.experiments;
        if running > 0 || concluded > 0 {
            out.push(String::new());
            out.push(format!(
                "prompt experiments: {running} running, {concluded} concluded"
            ));
        }

        if !self.gate_thresholds.is_empty() {
            out.push(String::new());
            out.push(format!(
                "adaptive gate thresholds: {} rungs tracked",
                self.gate_thresholds.len()
            ));
            for rung in &self.gate_thresholds {
                out.push(format!(
                    "  rung {}: pass_rate={:.0}% retries={} obs={} skip={}",
                    rung.rung,
                    rung.pass_rate * 100.0,
                    rung.retries,
                    rung.observations,
                    if rung.skip { "yes" } else { "no" },
                ));
            }
        }
    }

    /// The cost ledger's summary, when it has one.
    fn push_costs(&self, out: &mut Vec<String>) {
        let costs = &self.costs;
        if costs.total_usd.is_some() || !costs.by_model.is_empty() || !costs.by_plan.is_empty() {
            out.push(String::new());
            out.push("Cost Summary:".to_string());
            if let Some(total) = costs.total_usd {
                out.push(format!("  Total:    ${:.4}", total.max(0.0)));
            }
            if let Some(calls) = costs.unpriced_calls.filter(|calls| *calls > 0) {
                out.push(format!("  Unpriced: {}", unpriced_calls_summary(calls)));
            }
            if let Some(estimated) = costs.estimated_usd.filter(|cost| *cost > 0.0) {
                out.push(format!(
                    "  Estimated: ${estimated:.4} of the total, from usage no provider reported"
                ));
            }
            if let Some(fallback) = costs.fallback_usd.filter(|cost| *cost > 0.0) {
                out.push(format!(
                    "  At fallback rates: ${fallback:.4} of the total, for models with no price"
                ));
            }
            if let Some(today) = costs.today_usd {
                out.push(format!("  Today:    ${:.4}", today.max(0.0)));
            }
            if !costs.by_model.is_empty() {
                out.push(format!(
                    "  By model: {}",
                    format_cost_breakdown(&costs.by_model, 5)
                ));
            }
            if !costs.by_plan.is_empty() {
                out.push(format!(
                    "  By plan:  {}",
                    format_cost_breakdown(&costs.by_plan, 5)
                ));
            }
        }
    }

    /// The c-factor, when it was asked for.
    fn push_cfactor(&self, out: &mut Vec<String>) {
        if let Some(CFactorDetails { snapshot, trend }) = &self.cfactor {
            out.push(String::new());
            out.push(format!(
                "c-factor: {:.3} | trend={} | episodes={} | computed={}",
                snapshot.overall, trend, snapshot.episode_count, snapshot.computed_at
            ));
            let c = &snapshot.components;
            out.push(format!(
                "  gate={:.3} cost={:.3} speed={:.3} flow={:.3} first_try={:.3} knowledge={:.3} \
                 integration={:.3} convergence={:.3} turn={:.3} social={:.3}",
                c.gate_pass_rate,
                c.cost_efficiency,
                c.speed,
                c.information_flow_rate,
                c.first_try_rate,
                c.knowledge_growth,
                c.knowledge_integration_rate,
                c.convergence_velocity,
                c.turn_taking_equality,
                c.social_perceptiveness
            ));
            if !snapshot.agent_contributions.is_empty() {
                out.push(format!(
                    "  agent contributions: {}",
                    snapshot.top_agent_contribution_lines(3).join(", ")
                ));
            }
        }
    }
}

/// Read roko's internals once, for both views.
async fn collect_details(workdir: &Path, with_cfactor: bool) -> Result<StatusDetails> {
    let layout = roko_fs::RokoLayout::for_project(workdir);
    let roko_dir = layout.root().to_path_buf();
    let learn_dir = layout.learn_dir();
    let substrate = FileSubstrate::open(&roko_dir)
        .await
        .map_err(|e| anyhow!("open substrate: {e}"))?;
    let signals = substrate
        .query(&Query::all(), &Context::now())
        .await
        .map_err(|e| anyhow!("query: {e}"))?;
    let mut signal_counts: BTreeMap<String, usize> = BTreeMap::new();
    for signal in &signals {
        *signal_counts.entry(signal.kind.to_string()).or_default() += 1;
    }
    let mut episodes: Vec<&roko_core::Signal> = signals
        .iter()
        .filter(|signal| signal.kind == Kind::Episode)
        .collect();
    episodes.sort_by_key(|signal| std::cmp::Reverse(signal.created_at_ms));
    let verdicts = || {
        signals
            .iter()
            .filter(|signal| signal.kind == Kind::GateVerdict)
    };
    let mut gates = GateCounts {
        pass: verdicts()
            .filter(|v| v.tag("passed") == Some("true"))
            .count(),
        fail: verdicts()
            .filter(|v| v.tag("passed") == Some("false"))
            .count(),
    };

    let efficiency = read_efficiency_events(&learn_dir.join("efficiency.jsonl"))
        .await
        .unwrap_or_default();
    let latest_run = read_latest_run(workdir);
    let file_episodes = read_file_episode_status(workdir);
    let run_is_latest = latest_run.as_ref().is_some_and(|run| {
        run.newer_than(latest_episode_timestamp(&episodes, file_episodes.as_ref()))
    });
    let run_gates = latest_run.as_ref().filter(|run| run.has_gates());
    if run_is_latest && let Some(run) = run_gates {
        gates = GateCounts {
            pass: run.gate_pass,
            fail: run.gate_fail,
        };
    } else if gates.pass == 0 && gates.fail == 0 {
        let (pass, fail) = read_gate_result_counts(&learn_dir);
        gates = GateCounts { pass, fail };
        if pass == 0
            && fail == 0
            && let Some(run) = run_gates
        {
            gates = GateCounts {
                pass: run.gate_pass,
                fail: run.gate_fail,
            };
        }
    }

    let latest = latest_of(
        latest_run.as_ref().filter(|_| run_is_latest),
        episodes.first().copied(),
        file_episodes.as_ref(),
    );
    let episode_count = if episodes.is_empty() {
        file_episodes.as_ref().map_or(0, |status| status.count)
    } else {
        episodes.len()
    };

    let agent_pids = std::fs::read_dir(roko_dir.join("runtime")).map_or(0, |entries| {
        entries
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".pid"))
            .count()
    });

    let experiment_store = ExperimentStore::load_or_new(&learn_dir.join("experiments.json"));
    let experiments = ExperimentCounts {
        running: experiment_store.running_count(),
        concluded: experiment_store.concluded_count(),
    };

    let mut diagnostics = Vec::new();
    let costs = read_costs(&learn_dir, &mut diagnostics).await;
    let cfactor = if with_cfactor {
        Some(cfactor_details(&learn_dir).await?)
    } else {
        None
    };

    Ok(StatusDetails {
        signal_counts,
        efficiency_events: efficiency.len(),
        efficiency_by_role: compute_role_profiles(&efficiency),
        agent_pids,
        latest,
        episodes: episode_count,
        gates,
        experiments,
        gate_thresholds: gate_thresholds(workdir, &learn_dir),
        costs,
        cfactor,
        diagnostics,
    })
}

/// What `roko status --details` reports as the most recent: the run, when
/// it is newer than every episode; else the newest episode signal, else the
/// episode file's last.
fn latest_of(
    run: Option<&LatestRun>,
    episode: Option<&roko_core::Signal>,
    file_episodes: Option<&FileEpisodeStatus>,
) -> Option<Latest> {
    match (run, episode, file_episodes) {
        (Some(run), _, _) => Some(Latest::Run {
            run_id: run.run_id.clone(),
            at_ms: run.timestamp_ms,
            passed: run.passed,
            tasks_total: run.total_tasks,
            tasks_completed: run.tasks_completed,
            tasks_failed: run.tasks_failed,
        }),
        (None, Some(episode), _) => {
            let count = |tag: &str| {
                Some(
                    episode
                        .tag(tag)
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(0),
                )
            };
            Some(Latest::Episode {
                id: Some(episode.id.to_string()),
                passed: episode.tag("passed").map(|passed| passed == "true"),
                gates_passed: count("gates_passed"),
                gates_failed: count("gates_failed"),
            })
        }
        (None, None, Some(file)) => Some(Latest::Episode {
            id: file.id.clone(),
            passed: file.passed,
            gates_passed: None,
            gates_failed: None,
        }),
        (None, None, None) => None,
    }
}

/// The adaptive gate thresholds of each rung tracked; `retries=` and
/// `skip=` follow `[gates]`, as the budgets of plan runs do.
fn gate_thresholds(workdir: &Path, learn_dir: &Path) -> Vec<RungThreshold> {
    let mut thresholds = roko_gate::adaptive_threshold::AdaptiveThresholds::load_or_new(
        &learn_dir.join("gate-thresholds.json"),
    );
    let gates_config = roko_core::config::loader::load_config_unified(workdir)
        .map(|config| config.gates)
        .unwrap_or_default();
    thresholds.apply_gates_config(&gates_config);
    thresholds
        .all_rungs()
        .map(|(rung, stats)| RungThreshold {
            rung: *rung,
            pass_rate: stats.ema_pass_rate,
            retries: thresholds.suggested_max_retries(*rung),
            observations: stats.total_observations,
            skip: thresholds.should_skip_rung(*rung),
        })
        .collect()
}

/// The c-factor, computed now and not recorded (a view only reads, CLI-05), with its last week's
/// trend: from the snapshots on record to this one, as when `roko status --cfactor` appended it.
async fn cfactor_details(learn_dir: &Path) -> Result<CFactorDetails> {
    let snapshot = compute_cfactor_snapshot(learn_dir)
        .await
        .map_err(|e| anyhow!("compute the c-factor: {e}"))?;
    let mut history =
        crate::commands::dashboard::load_cfactor_history(learn_dir.join("c-factor.jsonl")).await;
    history.push(snapshot.clone());
    Ok(CFactorDetails {
        trend: cfactor_trend_arrow(&history, Duration::from_hours(168)),
        snapshot,
    })
}

/// The costs log's figures. A log that exists but can't be read is a diagnostic; a missing one
/// is no spend yet.
async fn read_costs(learn_dir: &Path, diagnostics: &mut Vec<StatusDiagnostic>) -> CostDetails {
    let path = learn_dir.join("costs.jsonl");
    let log = CostsLog::at(&path);
    let total_usd = match log.total_cost().await {
        Ok(total) => Some(total),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            diagnostics.push(StatusDiagnostic {
                source: "costs".into(),
                message: format!("could not read {}: {e}", path.display()),
            });
            None
        }
    };
    let (estimated_usd, fallback_usd, unpriced_calls) = if total_usd.is_some() {
        (
            log.estimated_cost().await.ok(),
            log.fallback_cost().await.ok(),
            log.unpriced_calls().await.ok(),
        )
    } else {
        (None, None, None)
    };
    CostDetails {
        total_usd,
        estimated_usd,
        fallback_usd,
        unpriced_calls,
        today_usd: log
            .daily_cost(1)
            .await
            .ok()
            .and_then(|days| days.last().map(|(_, cost)| *cost)),
        by_model: log
            .cost_by_model()
            .await
            .unwrap_or_default()
            .into_iter()
            .collect(),
        by_plan: log
            .cost_by_plan()
            .await
            .unwrap_or_default()
            .into_iter()
            .collect(),
    }
}

/// One line per role. The role profiles' cost figures come only from events whose cost was
/// measured: an event that consumed tokens but recorded $0 (a bench run of an external agent,
/// say) has an unknown cost, so it is counted as unknown rather than averaged in as free.
fn efficiency_role_lines(profiles: &[RoleCostProfile]) -> Vec<String> {
    profiles
        .iter()
        .map(|profile| {
            let cost = match (profile.avg_cost_usd, profile.p95_cost_usd) {
                (Some(avg_cost), Some(p95_cost)) => {
                    let mut cost = format!(
                        "avg_cost=${:.4}  p95_cost=${:.4}",
                        avg_cost.max(0.0),
                        p95_cost.max(0.0),
                    );
                    if profile.cost_unknown > 0 {
                        cost.push_str(&format!("  cost_unknown={}", profile.cost_unknown));
                    }
                    cost
                }
                _ => "avg_cost=unknown  p95_cost=unknown".to_string(),
            };
            format!(
                "  {:<16} {cost}  pass_rate={:.0}%  n={}",
                profile.role,
                profile.pass_rate * 100.0,
                profile.observations,
            )
        })
        .collect()
}

/// The `limit` largest costs, largest first, as `name=$cost, ...`.
fn format_cost_breakdown(costs: &BTreeMap<String, f64>, limit: usize) -> String {
    let mut entries: Vec<(&str, f64)> = costs
        .iter()
        .map(|(name, cost)| (name.as_str(), *cost))
        .collect();
    entries.sort_by(|(left_name, left_cost), (right_name, right_cost)| {
        right_cost
            .total_cmp(left_cost)
            .then_with(|| left_name.cmp(right_name))
    });
    entries.truncate(limit);
    if entries.is_empty() {
        return "none".to_string();
    }
    entries
        .into_iter()
        .map(|(name, cost)| format!("{name}=${:.4}", cost.max(0.0)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The episode log's count and newest entry.
struct FileEpisodeStatus {
    count: usize,
    id: Option<String>,
    passed: Option<bool>,
    timestamp_ms: Option<u64>,
}

fn read_file_episode_status(workdir: &Path) -> Option<FileEpisodeStatus> {
    let layout = roko_fs::RokoLayout::for_project(workdir);
    for path in [
        layout.episodes_path(),
        layout.learn_dir().join("episodes.jsonl"),
        layout.memory_dir().join("episodes.jsonl"),
    ] {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let mut status = FileEpisodeStatus {
            count: 0,
            id: None,
            passed: None,
            timestamp_ms: None,
        };
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            status.count += 1;
            let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if let Some(id) = value.get("id").and_then(serde_json::Value::as_str) {
                status.id = Some(id.to_owned());
            }
            if let Some(passed) = value
                .get("success")
                .and_then(serde_json::Value::as_bool)
                .or_else(|| value.get("passed").and_then(serde_json::Value::as_bool))
            {
                status.passed = Some(passed);
            }
            if let Some(timestamp_ms) = json_timestamp_ms(&value) {
                status.timestamp_ms = Some(timestamp_ms);
            }
        }
        if status.count > 0 {
            return Some(status);
        }
    }
    None
}

/// The newest run line of `.roko/events.jsonl`, with the gate verdicts its run recorded.
struct LatestRun {
    run_id: Option<String>,
    timestamp_ms: u64,
    passed: Option<bool>,
    total_tasks: Option<usize>,
    tasks_completed: Option<usize>,
    tasks_failed: Option<usize>,
    gate_pass: usize,
    gate_fail: usize,
}

impl LatestRun {
    const fn has_gates(&self) -> bool {
        self.gate_pass > 0 || self.gate_fail > 0
    }

    fn newer_than(&self, timestamp_ms: Option<u64>) -> bool {
        timestamp_ms.is_none_or(|timestamp_ms| self.timestamp_ms >= timestamp_ms)
    }
}

fn latest_episode_timestamp(
    substrate_episodes: &[&roko_core::Signal],
    file_episode_status: Option<&FileEpisodeStatus>,
) -> Option<u64> {
    substrate_episodes
        .first()
        .and_then(|episode| u64::try_from(episode.created_at_ms).ok())
        .or_else(|| file_episode_status.and_then(|status| status.timestamp_ms))
}

/// Read `.roko/events.jsonl` in one pass: the newest `run.started`/`run.completed` line, and
/// the gate verdicts of each run, so only the newest run's count is kept, not the file.
fn read_latest_run(workdir: &Path) -> Option<LatestRun> {
    let text =
        std::fs::read_to_string(roko_fs::RokoLayout::for_project(workdir).events_jsonl_path())
            .ok()?;
    let mut latest: Option<(u64, serde_json::Value)> = None;
    let mut gates_by_run: HashMap<Option<String>, (usize, usize)> = HashMap::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        match event.get("type").and_then(serde_json::Value::as_str) {
            Some("run.completed" | "run.started") => {
                if let Some(timestamp_ms) = json_timestamp_ms(&event)
                    && latest.as_ref().is_none_or(|(at, _)| timestamp_ms >= *at)
                {
                    latest = Some((timestamp_ms, event));
                }
            }
            Some("gate.completed") => {
                let run_id = event
                    .get("run_id")
                    .and_then(serde_json::Value::as_str)
                    .map(ToOwned::to_owned);
                let counts = gates_by_run.entry(run_id).or_default();
                let verdicts = event.get("verdicts").and_then(serde_json::Value::as_array);
                let passes: Vec<Option<bool>> = match verdicts {
                    Some(verdicts) => verdicts
                        .iter()
                        .map(|verdict| verdict.get("passed").and_then(serde_json::Value::as_bool))
                        .collect(),
                    None => vec![event.get("passed").and_then(serde_json::Value::as_bool)],
                };
                for passed in passes {
                    match passed {
                        Some(true) => counts.0 += 1,
                        Some(false) => counts.1 += 1,
                        None => {}
                    }
                }
            }
            _ => {}
        }
    }
    let (timestamp_ms, event) = latest?;
    let run_id = event
        .get("run_id")
        .and_then(serde_json::Value::as_str)
        .map(ToOwned::to_owned);
    let (gate_pass, gate_fail) = gates_by_run.get(&run_id).copied().unwrap_or_default();
    Some(LatestRun {
        timestamp_ms,
        passed: event
            .get("outcome")
            .and_then(serde_json::Value::as_str)
            .map(|outcome| outcome == "succeeded"),
        total_tasks: json_usize(&event, "total_tasks"),
        tasks_completed: json_usize(&event, "tasks_completed"),
        tasks_failed: json_usize(&event, "tasks_failed"),
        run_id,
        gate_pass,
        gate_fail,
    })
}

fn json_usize(value: &serde_json::Value, key: &str) -> Option<usize> {
    value
        .get(key)
        .and_then(serde_json::Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
}

fn json_timestamp_ms(value: &serde_json::Value) -> Option<u64> {
    value
        .get("timestamp_ms")
        .and_then(serde_json::Value::as_u64)
        .or_else(|| {
            value
                .get("created_at_ms")
                .and_then(serde_json::Value::as_u64)
        })
}

/// The efficiency log's gate results: (passed, failed).
fn read_gate_result_counts(learn_dir: &Path) -> (usize, usize) {
    let Ok(text) = std::fs::read_to_string(learn_dir.join("efficiency.jsonl")) else {
        return (0, 0);
    };
    let mut passed = 0;
    let mut failed = 0;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if value.get("kind").and_then(serde_json::Value::as_str) != Some("gate_result") {
            continue;
        }
        match value.get("passed").and_then(serde_json::Value::as_bool) {
            Some(true) => passed += 1,
            Some(false) => failed += 1,
            None => {}
        }
    }
    (passed, failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_learn::efficiency::AgentEfficiencyEvent;

    fn efficiency_event(role: &str, cost_usd: f64) -> AgentEfficiencyEvent {
        let mut event = AgentEfficiencyEvent::default_event();
        event.role = role.to_string();
        event.input_tokens = 100;
        event.output_tokens = 20;
        event.cost_usd = cost_usd;
        event.gate_passed = Some(true);
        event
    }

    #[test]
    fn cfactor_shows_unknown_cost_as_unknown() {
        let lines = efficiency_role_lines(&compute_role_profiles(&[
            // Bench runs of an external agent: tokens, but no measured cost.
            efficiency_event("BenchAgent", 0.0),
            efficiency_event("BenchAgent", 0.0),
            efficiency_event("Implementer", 0.5),
            efficiency_event("Implementer", 0.0),
        ]));
        let line = |role: &str| {
            lines
                .iter()
                .find(|line| line.contains(role))
                .cloned()
                .unwrap_or_default()
        };

        let bench = line("BenchAgent");
        assert!(bench.contains("avg_cost=unknown"), "{bench}");
        assert!(
            !bench.contains('$'),
            "an unknown cost must not print as dollars: {bench}"
        );
        assert!(bench.contains("n=2"), "{bench}");

        // The one measured cost is averaged alone; the other is counted.
        let implementer = line("Implementer");
        assert!(implementer.contains("avg_cost=$0.5000"), "{implementer}");
        assert!(implementer.contains("cost_unknown=1"), "{implementer}");
        assert!(implementer.contains("n=2"), "{implementer}");
    }

    /// CLI-05: `roko status --cfactor` only reads: it computes the C-Factor and records nothing,
    /// and its trend runs from the snapshots on record to the one it computed.
    #[tokio::test]
    async fn the_cfactor_is_computed_and_not_recorded() {
        let dir = tempfile::tempdir().expect("tempdir");
        let learn = dir.path().join(".roko").join("learn");
        std::fs::create_dir_all(&learn).expect("learn dir");
        let history = learn.join("c-factor.jsonl");

        let details = cfactor_details(&learn).await.expect("the c-factor");
        assert!(!history.exists(), "nothing is recorded");
        assert_eq!(details.trend, "→", "one snapshot has no trend");

        // A snapshot on record, two days ago and higher than now: it fell.
        let mut earlier = details.snapshot.clone();
        earlier.overall += 0.5;
        earlier.computed_at = chrono::Utc::now() - chrono::Duration::days(2);
        let line = format!(
            "{}\n",
            serde_json::to_string(&earlier).expect("snapshot JSON")
        );
        std::fs::write(&history, &line).expect("c-factor history");
        let details = cfactor_details(&learn).await.expect("the c-factor");
        assert_eq!(details.trend, "↓");
        assert_eq!(
            std::fs::read_to_string(&history).expect("history"),
            line,
            "the history is as it was"
        );
    }

    /// CLI-05: `roko status --quick --json` gives the values its three lines say, and whether
    /// the setup is healthy, which its exit code says too.
    #[test]
    fn quick_status_json_says_what_its_lines_say() {
        let dir = tempfile::tempdir().expect("tempdir");
        let quick = QuickStatus {
            provider: None,
            learning: false,
            workspace: dir.path().to_path_buf(),
            roko_toml: false,
            healthy: false,
        };
        assert_eq!(
            quick.lines(),
            [
                "provider:   NONE — run `roko config providers available`",
                "learning:   no data yet",
                "workspace:  no roko.toml — run `roko init`",
            ]
        );
        let json = serde_json::to_value(&quick).expect("quick JSON");
        assert_eq!(
            json,
            serde_json::json!({
                "provider": null,
                "learning": false,
                "workspace": dir.path().display().to_string(),
                "roko_toml": false,
                "healthy": false,
            })
        );

        let set_up = QuickStatus {
            provider: Some("claude CLI".to_string()),
            learning: true,
            roko_toml: true,
            healthy: true,
            ..quick
        };
        assert_eq!(
            set_up.lines(),
            [
                "provider:   claude CLI".to_string(),
                "learning:   active (cascade router data present)".to_string(),
                format!("workspace:  {}", dir.path().display()),
            ]
        );
    }

    /// The newest run line is the latest run, and only its own gate verdicts count, in one
    /// pass over the event log.
    #[test]
    fn the_latest_run_counts_its_own_gate_verdicts() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join(".roko")).expect("create .roko");
        let lines = [
            serde_json::json!({"type": "run.started", "run_id": "r1", "timestamp_ms": 10}),
            serde_json::json!({"type": "gate.completed", "run_id": "r1", "passed": false}),
            serde_json::json!({"type": "run.started", "run_id": "r2", "timestamp_ms": 20}),
            serde_json::json!({"type": "gate.completed", "run_id": "r2",
                "verdicts": [{"passed": true}, {"passed": true}, {"passed": false}]}),
            serde_json::json!({"type": "run.completed", "run_id": "r2", "timestamp_ms": 30,
                "outcome": "succeeded", "total_tasks": 2, "tasks_completed": 2}),
        ];
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        std::fs::write(dir.path().join(".roko/events.jsonl"), text).expect("write events");

        let run = read_latest_run(dir.path()).expect("a run");
        assert_eq!(run.run_id.as_deref(), Some("r2"));
        assert_eq!(run.timestamp_ms, 30);
        assert_eq!(run.passed, Some(true));
        assert_eq!((run.gate_pass, run.gate_fail), (2, 1));
        assert_eq!(run.total_tasks, Some(2));
    }
}
