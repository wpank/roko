//! What `roko status` says (gap-7a3f11), in roko's design system: what is
//! running, how the last runs ended, what they spent, and the one thing to do
//! next, as a command to paste. roko's internals (signal counts, efficiency
//! events, gate thresholds) are `roko status --details`.
//!
//! [`WorkspaceStatus`] is the one model of that report: [`lines`] renders it
//! for a person, and [`StatusReport`] serializes the same values for
//! `roko status --json`, so the two views can't disagree.
//!
//! It reads every run on record, so its cost grows with the workspace's
//! history (PERF-06). Each run's checkpoint manifest is read once; the
//! merge commands of every delivered run come from three git calls over the
//! checkout's branches, whatever the number of runs ([`MergeCommands`]), and
//! the listed runs' estimated rates from one read of the costs log. A run's
//! checkpoint inspection (its passed tasks and SPENT, which read its
//! activity log) is done only for the runs a view lists: all of them for
//! `--json` and `roko show` ([`collect`]), the newest [`SHOWN_RUNS`] for the
//! text ([`collect_shown`]), which counts the rest. Next comes from every
//! run on record either way.
//!
//! [`RunState`] is also the run-state vocabulary of `roko plan status --json`
//! and `roko diagnose --json`, and the three give a run's tasks and spend
//! under the same keys (`tasks`, `spent_usd`; CLI-01).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::graph_checkpoint::{CheckpointView, GraphCheckpointPaths, GraphCheckpointStatus};
use crate::graph_execution::batch::MergeCommands;
use crate::term_style::{self, Glyph, Role, Style};

/// The most recent runs `roko status` lists.
pub const SHOWN_RUNS: usize = 5;

/// How a run stands, in the design system's words: the one run-state
/// vocabulary of `roko status --json`, `roko plan status --json` and `roko
/// diagnose --json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    /// roko is working on it.
    Running,
    /// Every check passed.
    Passed,
    /// It finished, but no check ran on some of its work.
    NotChecked,
    /// A check still failed after the last try, or roko hit an error.
    Failed,
    /// The person stopped it.
    Stopped,
    /// roko itself stopped (a restart or a crash): it can resume.
    Interrupted,
}

impl From<GraphCheckpointStatus> for RunState {
    /// A run's state from its checkpoint's status as it stands now
    /// ([`crate::graph_checkpoint::CheckpointView::status_now`]).
    fn from(status: GraphCheckpointStatus) -> Self {
        match status {
            GraphCheckpointStatus::Running => Self::Running,
            GraphCheckpointStatus::Succeeded => Self::Passed,
            GraphCheckpointStatus::Unverified => Self::NotChecked,
            GraphCheckpointStatus::Failed => Self::Failed,
            GraphCheckpointStatus::Cancelled => Self::Stopped,
            GraphCheckpointStatus::Interrupted => Self::Interrupted,
        }
    }
}

/// A checkpoint status serialized as the [`RunState`] it reads as, for the
/// JSON of a view that keeps the checkpoint's own status.
///
/// # Errors
///
/// The serializer's.
pub fn serialize_run_state<S: serde::Serializer>(
    status: &GraphCheckpointStatus,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    RunState::from(*status).serialize(serializer)
}

/// One run, as its plan's checkpoint recorded it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RunEntry {
    /// The plan's id: what `roko diagnose` takes.
    pub plan_id: String,
    /// What the person calls it: the plan's id, or a one-task run's request.
    pub name: String,
    /// Where it stands.
    pub state: RunState,
    /// When it last changed, as Unix milliseconds.
    pub at_ms: i64,
    /// Its TASKS by the one rule
    /// ([`crate::graph_checkpoint::CheckpointInspection::tasks_reading`]):
    /// its plan's tasks that passed, and all of them (`{"passed": ..,
    /// "total": ..}` in JSON), as `roko plan status` and `roko diagnose` read
    /// them.
    #[serde(serialize_with = "serialize_tasks")]
    pub tasks: (usize, usize),
    /// What it spent: SPENT by the one rule
    /// ([`crate::graph_checkpoint::CheckpointInspection::spent_usd`]), so a
    /// running run reads as `roko plan status` reads it.
    pub spent_usd: f64,
    /// The models whose rates estimated some of its calls, on models roko
    /// has no price for (`roko_learn::costs_log::run_priced_as`): its spend
    /// includes estimates when this names any, which the text marks
    /// (gap-fc9855).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub priced_as: Vec<String>,
    /// The plan's directory, as a person types it: what `roko run` takes.
    pub dir: String,
    /// The command that takes its delivered work into the checkout, while
    /// the checkout doesn't have it.
    pub merge_command: Option<String>,
}

/// What `roko status` reports.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct WorkspaceStatus {
    /// The project's name: its directory's.
    pub project: String,
    /// The runs it lists, newest first: every run on record from
    /// [`collect`], the newest [`SHOWN_RUNS`] from [`collect_shown`].
    pub runs: Vec<RunEntry>,
    /// The runs on record that `runs` leaves out, which the text counts.
    /// Never in `--json`, which lists every run.
    #[serde(skip)]
    pub earlier_runs: usize,
    /// Plans under `plans/`.
    pub plans: usize,
    /// Spent today and this month (UTC days).
    pub today_usd: f64,
    /// Spent this month.
    pub month_usd: f64,
    /// Calls with no known price, which the spend leaves out (gap-2bec05).
    pub unpriced_calls: usize,
    /// The command the Next line shows: the newest run on record that wants
    /// something, by [`next_step`]'s rule, whether `runs` lists it or not.
    pub next: Option<String>,
}

/// A run's tasks that passed, and all of them, as every view's JSON gives
/// them: `{"passed": .., "total": ..}`.
///
/// # Errors
///
/// The serializer's.
pub fn serialize_tasks<S: serde::Serializer>(
    tasks: &(usize, usize),
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeStruct as _;
    let mut out = serializer.serialize_struct("Tasks", 2)?;
    out.serialize_field("passed", &tasks.0)?;
    out.serialize_field("total", &tasks.1)?;
    out.end()
}

/// What `roko status --json` prints: the [`WorkspaceStatus`] that [`lines`]
/// renders, field for field, its Next command included, and the caller's
/// internals under `details` when they were asked for.
#[derive(Debug, Serialize)]
pub struct StatusReport<'a, D> {
    /// The report the text view renders.
    #[serde(flatten)]
    pub status: &'a WorkspaceStatus,
    /// roko's internals (`roko status --details`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<&'a D>,
}

impl<'a, D> StatusReport<'a, D> {
    /// The report for `status`, with `details` when they were asked for.
    #[must_use]
    pub const fn new(status: &'a WorkspaceStatus, details: Option<&'a D>) -> Self {
        Self { status, details }
    }
}

/// One run on record, from its plan's checkpoint manifest, read once: what
/// counting and ordering the runs and choosing the Next command need. What
/// only a listed row shows is read by [`RunRecord::entry`].
struct RunRecord {
    plan_id: String,
    run_id: String,
    name: String,
    dir: String,
    state: RunState,
    at_ms: i64,
    /// Its plan's tasks, by id.
    tasks: Vec<String>,
    /// The batch branch it delivered its work into, when it did.
    branch: Option<String>,
    /// The command that takes that work into the checkout, while the
    /// checkout doesn't have it.
    merge_command: Option<String>,
}

impl RunRecord {
    /// The row of a run a view lists: its TASKS and SPENT, from its
    /// checkpoint's inspection, which reads its activity log, and the rates
    /// that estimated its calls, from `priced_as`.
    fn entry(
        self,
        workdir: &Path,
        priced_as: &std::collections::HashMap<String, Vec<String>>,
    ) -> RunEntry {
        let inspection =
            crate::graph_checkpoint::inspect_canonical_checkpoint(workdir, &self.plan_id)
                .ok()
                .flatten();
        RunEntry {
            tasks: inspection
                .as_ref()
                .map_or((0, self.tasks.len()), |inspection| {
                    inspection.tasks_reading(self.tasks.iter().map(String::as_str))
                }),
            spent_usd: inspection
                .as_ref()
                .and_then(crate::graph_checkpoint::CheckpointInspection::spent_usd)
                .unwrap_or(0.0),
            priced_as: priced_as.get(&self.run_id).cloned().unwrap_or_default(),
            plan_id: self.plan_id,
            name: self.name,
            state: self.state,
            at_ms: self.at_ms,
            dir: self.dir,
            merge_command: self.merge_command,
        }
    }
}

/// Every run on record, newest first: each plan's checkpoint under
/// `.roko/state/graph/` whose status reads and whose plan's `tasks.toml`
/// parses (a plan under `plans/`, or a one-task run's), each manifest read
/// once (PERF-06).
fn run_records(
    workdir: &Path,
    plan_dirs: &BTreeMap<String, crate::orchestrator::plan_discovery::PlanDir>,
) -> Vec<RunRecord> {
    let layout = roko_fs::RokoLayout::for_project(workdir);
    let entries = std::fs::read_dir(layout.graph_root())
        .map(|entries| entries.flatten().collect::<Vec<_>>())
        .unwrap_or_default();
    let mut records = Vec::new();
    for entry in entries {
        let Some(view) =
            CheckpointView::load_file(&GraphCheckpointPaths::in_dir(&entry.path()).manifest)
        else {
            continue;
        };
        let plan_id = view.plan_id().map_or_else(
            || entry.file_name().to_string_lossy().into_owned(),
            str::to_string,
        );
        // A manifest outside its plan's own directory is not the plan's
        // checkpoint, which `roko plan status` and `roko diagnose` read: the
        // plan's own directory lists its run.
        if entry.file_name().to_str()
            != Some(roko_core::layout::graph_plan_component(&plan_id).as_str())
        {
            continue;
        }
        let Some(status) = view.status_now(workdir) else {
            continue;
        };
        let run_id = view.run_id().unwrap_or_default().to_string();
        // The plan's tasks: a plan under plans/, or a one-task run's plan.
        let one_task = layout.runs_dir().join(&run_id).join("tasks.toml");
        let (tasks_path, one_task_run) = match plan_dirs.get(&plan_id) {
            Some(plan_dir) => (plan_dir.dir.join("tasks.toml"), false),
            None if !run_id.is_empty() && one_task.is_file() => (one_task, true),
            None => continue,
        };
        let Ok(tasks) = crate::task_parser::TasksFile::parse(&tasks_path) else {
            continue;
        };
        let name = if one_task_run {
            format!(
                "\u{201c}{}\u{201d}",
                tasks.meta.title.as_deref().unwrap_or(plan_id.as_str())
            )
        } else {
            plan_id.clone()
        };
        records.push(RunRecord {
            dir: shown(workdir, tasks_path.parent().unwrap_or(workdir)),
            name,
            state: RunState::from(status),
            at_ms: view.updated_at_ms().unwrap_or(0),
            tasks: tasks.tasks.into_iter().map(|task| task.id).collect(),
            branch: view.batch_delivery().map(|delivery| delivery.branch),
            merge_command: None,
            plan_id,
            run_id,
        });
    }
    records.sort_by(|left, right| right.at_ms.cmp(&left.at_ms));
    records
}

/// What `roko status --json` reports and `roko show` lists: every run on
/// record, each read in full, and the workspace's spend from
/// `.roko/learn/costs.jsonl`.
pub async fn collect(workdir: &Path) -> WorkspaceStatus {
    collect_listing(workdir, usize::MAX).await
}

/// What `roko status` prints: [`collect`]'s report, with the newest
/// [`SHOWN_RUNS`] runs read in full and the rest counted, so it reads the
/// same lines from much less (PERF-06).
pub async fn collect_shown(workdir: &Path) -> WorkspaceStatus {
    collect_listing(workdir, SHOWN_RUNS).await
}

/// The report with the newest `listed` runs read in full.
async fn collect_listing(workdir: &Path, listed: usize) -> WorkspaceStatus {
    let layout = roko_fs::RokoLayout::for_project(workdir);
    let plan_dirs = crate::plan::plan_dirs_by_id(workdir);
    let mut records = run_records(workdir, &plan_dirs);
    if records.iter().any(|record| record.branch.is_some()) {
        let merges = MergeCommands::read(workdir).await;
        for record in &mut records {
            record.merge_command = record
                .branch
                .as_deref()
                .and_then(|branch| merges.of(branch));
        }
    }
    let next = records.iter().find_map(|record| {
        run_next(
            record.state,
            &record.plan_id,
            &record.dir,
            record.merge_command.as_deref(),
        )
    });
    let earlier_runs = records.len().saturating_sub(listed);
    records.truncate(listed);
    let run_ids: Vec<&str> = records
        .iter()
        .map(|record| record.run_id.as_str())
        .filter(|run_id| !run_id.is_empty())
        .collect();
    let priced_as = roko_learn::costs_log::runs_priced_as(&layout.costs_path(), &run_ids);
    let runs = records
        .into_iter()
        .map(|record| record.entry(workdir, &priced_as))
        .collect();
    let costs = roko_learn::costs_log::CostsLog::at(&layout.costs_path());
    let days = costs.daily_cost(31).await.unwrap_or_default();
    let unpriced_calls = costs.unpriced_calls().await.unwrap_or(0);
    let month = chrono::Utc::now().format("%Y-%m").to_string();
    WorkspaceStatus {
        project: workdir.file_name().map_or_else(
            || workdir.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        ),
        runs,
        earlier_runs,
        plans: plan_dirs.len(),
        today_usd: days.last().map_or(0.0, |(_, usd)| *usd),
        month_usd: days
            .iter()
            .filter(|(day, _)| day.starts_with(&month))
            .map(|(_, usd)| usd)
            .sum(),
        unpriced_calls,
        next,
    }
}

/// `run`'s spend as its row shows it, marked `*` when it holds estimates.
fn spent(run: &RunEntry) -> String {
    let money = term_style::money(run.spent_usd);
    if run.priced_as.is_empty() {
        money
    } else {
        format!("{money}*")
    }
}

/// `path` as a person types it in `workdir`.
fn shown(workdir: &Path, path: &Path) -> String {
    path.strip_prefix(workdir)
        .map_or_else(|_| path.to_path_buf(), PathBuf::from)
        .display()
        .to_string()
}

/// When something happened, as the design system says it: `just now`,
/// `12 min ago`, `today 14:05`, `yesterday 09:12`, `12 Nov`.
#[must_use]
pub fn ago(at_ms: i64, now_ms: i64) -> String {
    use chrono::{Local, TimeZone};
    let elapsed = Duration::from_millis(u64::try_from(now_ms - at_ms).unwrap_or(0));
    if elapsed.as_secs() < 60 {
        return "just now".to_string();
    }
    if elapsed.as_secs() < 3600 {
        return format!("{} min ago", elapsed.as_secs() / 60);
    }
    let (Some(at), Some(now)) = (
        Local.timestamp_millis_opt(at_ms).single(),
        Local.timestamp_millis_opt(now_ms).single(),
    ) else {
        return String::new();
    };
    if at.date_naive() == now.date_naive() {
        format!("today {}", at.format("%H:%M"))
    } else if now.date_naive().pred_opt() == Some(at.date_naive()) {
        format!("yesterday {}", at.format("%H:%M"))
    } else {
        at.format("%-d %b").to_string()
    }
}

/// The one thing to do next, from the newest of `runs` that wants
/// something: a failed run's diagnosis, a stopped run's resume, or delivered
/// work's merge.
#[must_use]
pub fn next_step(runs: &[RunEntry]) -> Option<String> {
    runs.iter().find_map(|run| {
        run_next(
            run.state,
            &run.plan_id,
            &run.dir,
            run.merge_command.as_deref(),
        )
    })
}

/// What one run wants done next, if anything: [`next_step`]'s rule.
fn run_next(
    state: RunState,
    plan_id: &str,
    dir: &str,
    merge_command: Option<&str>,
) -> Option<String> {
    match state {
        RunState::Failed => Some(format!("roko diagnose {plan_id}")),
        RunState::Interrupted | RunState::Stopped => Some(format!("roko run {dir} --resume-plan")),
        RunState::Passed | RunState::NotChecked => merge_command.map(str::to_string),
        RunState::Running => None,
    }
}

/// The note a spend that holds estimates gets (gap-fc9855): calls on a
/// model roko has no price for, counted at the rates of `priced_as` (the
/// fallback rate, SL-02). `None` when it holds none. `roko status`,
/// `roko plan status` and `roko diagnose` say it beside SPENT, whose number
/// it leaves as it is.
#[must_use]
pub fn estimate_note(priced_as: &[String]) -> Option<String> {
    (!priced_as.is_empty()).then(|| {
        format!(
            "The spend includes estimates: calls on a model with no price, counted at the \
             rates of {}.",
            priced_as.join(" and ")
        )
    })
}

/// What `roko status` prints.
#[must_use]
pub fn lines(status: &WorkspaceStatus, style: Style, now_ms: i64) -> Vec<String> {
    let dot = format!(" {} ", style.glyph(Glyph::Dot));
    let mut facts = vec![term_style::plural(status.plans, "plan", "plans")];
    facts.push(format!("{} today", term_style::money(status.today_usd)));
    facts.push(format!(
        "{} this month",
        term_style::money(status.month_usd)
    ));
    let mut out = vec![
        format!(
            "{} {}  status {}",
            style.paint(Role::Mark, style.glyph(Glyph::Mark)),
            style.bold("roko"),
            style.bold(&status.project)
        ),
        format!("  {}", style.paint(Role::Dim, facts.join(&dot))),
    ];
    if status.unpriced_calls > 0 {
        out.push(format!(
            "  {}",
            style.paint(
                Role::Dim,
                format!(
                    "{} {} no known price; the spend leaves {} out.",
                    term_style::plural(status.unpriced_calls, "call", "calls"),
                    if status.unpriced_calls == 1 {
                        "has"
                    } else {
                        "have"
                    },
                    if status.unpriced_calls == 1 {
                        "it"
                    } else {
                        "them"
                    }
                )
            )
        ));
    }
    out.push(String::new());
    if status.runs.is_empty() {
        out.push(format!(
            "  {}",
            style.paint(
                Role::Dim,
                "No runs yet. Run a plan with `roko run plans/<plan>`."
            )
        ));
        return out;
    }
    let shown_runs: Vec<&RunEntry> = status.runs.iter().take(SHOWN_RUNS).collect();
    let rows: Vec<(String, String, String, &RunEntry)> = shown_runs
        .iter()
        .map(|run| {
            let (glyph, word) = match run.state {
                RunState::Running => (
                    style.paint(Role::Live, style.glyph(Glyph::Running)),
                    "running",
                ),
                RunState::Passed => (style.paint(Role::Pass, style.glyph(Glyph::Pass)), "done"),
                RunState::NotChecked => (
                    style.paint(Role::Dim, style.glyph(Glyph::NotChecked)),
                    "not checked",
                ),
                RunState::Failed => (style.paint(Role::Fail, style.glyph(Glyph::Fail)), "failed"),
                RunState::Stopped => (
                    style.paint(Role::Dim, style.glyph(Glyph::Stopped)),
                    "stopped",
                ),
                RunState::Interrupted => (
                    style.paint(Role::You, style.glyph(Glyph::Interrupted)),
                    "interrupted",
                ),
            };
            let when = if run.state == RunState::Running {
                word.to_string()
            } else {
                format!("{word} {}", ago(run.at_ms, now_ms))
            };
            let (done, all) = run.tasks;
            let tasks = format!("{done}/{all} {}", if all == 1 { "task" } else { "tasks" });
            (glyph, when, tasks, *run)
        })
        .collect();
    let when_w = rows
        .iter()
        .map(|(_, when, _, _)| when.len())
        .max()
        .unwrap_or(10);
    // The name takes what the other columns leave, at most 28 columns, and
    // a row never reaches the terminal's last column: "  G " + name + "  " +
    // when + "  " + tasks (9) + "  " + money (6) + "  " + "not merged" (10).
    let name_w = shown_runs
        .iter()
        .map(|run| term_style::visible_width(&run.name))
        .max()
        .unwrap_or(8)
        .clamp(8, 28)
        .min(
            style
                .width()
                .saturating_sub(4 + 2 + when_w + 2 + 9 + 2 + 6 + 2 + 10 + 1),
        )
        .max(8);
    for (glyph, when, tasks, run) in &rows {
        let note = if run.merge_command.is_some() {
            style.paint(Role::Dim, "not merged")
        } else {
            String::new()
        };
        let line = format!(
            "  {glyph} {}  {}  {}  {}  {note}",
            term_style::pad(&term_style::truncate(&run.name, name_w), name_w),
            term_style::pad(when, when_w),
            term_style::pad(tasks, 9),
            term_style::pad_left(&spent(run), 6),
        );
        out.push(line.trim_end().to_string());
    }
    // The runs whose spend holds estimates, marked `*` (gap-fc9855).
    let mut estimated: Vec<String> = Vec::new();
    for model in shown_runs.iter().flat_map(|run| &run.priced_as) {
        if !estimated.contains(model) {
            estimated.push(model.clone());
        }
    }
    if let Some(note) = estimate_note(&estimated) {
        out.push(format!("  {}", style.paint(Role::Dim, format!("* {note}"))));
    }
    let earlier = status.runs.len().saturating_sub(SHOWN_RUNS) + status.earlier_runs;
    if earlier > 0 {
        out.push(format!(
            "  {}",
            style.paint(Role::Dim, format!("and {earlier} earlier"))
        ));
    }
    if let Some(next) = &status.next {
        out.extend(term_style::next_lines(style, next));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_794_480_000_000;

    fn run(
        name: &str,
        state: RunState,
        minutes_ago: i64,
        tasks: (usize, usize),
        usd: f64,
    ) -> RunEntry {
        RunEntry {
            plan_id: name.to_string(),
            name: name.to_string(),
            state,
            at_ms: NOW - minutes_ago * 60_000,
            tasks,
            spent_usd: usd,
            priced_as: Vec::new(),
            dir: format!("plans/{name}"),
            merge_command: None,
        }
    }

    /// A report that lists `runs`, every run on record, with the Next
    /// command they give.
    fn listing(runs: Vec<RunEntry>) -> WorkspaceStatus {
        WorkspaceStatus {
            next: next_step(&runs),
            runs,
            ..WorkspaceStatus::default()
        }
    }

    /// gap-fc9855: a run whose spend holds estimates, for calls on a model
    /// roko has no price for, is marked `*` with its spend unchanged, and a
    /// note under the runs names the rates once; `--json` names them on the
    /// run. A run without estimates is as it was.
    #[test]
    fn status_marks_a_spend_that_holds_estimates() {
        let mut estimated = run("local", RunState::Passed, 3, (2, 2), 0.25);
        estimated.priced_as = vec!["claude-fable-5-1".into()];
        let status = WorkspaceStatus {
            project: "app".into(),
            plans: 2,
            today_usd: 0.35,
            month_usd: 0.35,
            ..listing(vec![
                estimated,
                run("greeting", RunState::Passed, 4, (1, 1), 0.10),
            ])
        };
        let text = lines(&status, Style::plain(), NOW).join("\n");
        let row = |name: &str| {
            text.lines()
                .find(|line| line.contains(name))
                .unwrap_or_else(|| panic!("no row for {name}: {text}"))
                .split_whitespace()
                .collect::<Vec<_>>()
        };
        assert!(row("local").contains(&"$0.25*"), "{text}");
        assert!(row("greeting").contains(&"$0.10"), "{text}");
        let note = "* The spend includes estimates: calls on a model with no price, counted at \
                    the rates of claude-fable-5-1.";
        assert_eq!(text.matches(note).count(), 1, "{text}");

        let json = serde_json::to_value(StatusReport::<()>::new(&status, None)).expect("json");
        assert_eq!(
            json["runs"][0]["priced_as"],
            serde_json::json!(["claude-fable-5-1"])
        );
        assert!(json["runs"][1].get("priced_as").is_none(), "{json}");
        assert_eq!(json["runs"][0]["spent_usd"], 0.25, "{json}");

        let plain = WorkspaceStatus {
            runs: vec![run("greeting", RunState::Passed, 4, (1, 1), 0.10)],
            ..status
        };
        let text = lines(&plain, Style::plain(), NOW).join("\n");
        assert!(!text.contains("estimates"), "{text}");
    }

    #[test]
    fn status_says_what_runs_and_how_the_last_runs_ended() {
        let mut greeting = run("greeting", RunState::Passed, 3, (3, 3), 0.4363);
        greeting.merge_command = Some("git merge --ff-only roko/work/greeting".into());
        let mut farewell = run("run-1", RunState::Passed, 4, (1, 1), 0.1007);
        farewell.name = "\u{201c}Give greeting.py a farewell(name) function\u{201d}".into();
        let status = WorkspaceStatus {
            project: "greeting-app".into(),
            plans: 3,
            today_usd: 0.839,
            month_usd: 0.839,
            ..listing(vec![
                run("broken", RunState::Failed, 2, (0, 1), 0.302),
                greeting,
                farewell,
            ])
        };
        let text = lines(&status, Style::plain(), NOW).join("\n");
        insta::assert_snapshot!("status", text);
        assert_eq!(status.next.as_deref(), Some("roko diagnose broken"));
        // At 80 columns the names give way: no row reaches the last column.
        let narrow = lines(&status, Style::plain().with_live(true).with_width(80), NOW);
        assert!(
            narrow
                .iter()
                .all(|line| term_style::visible_width(line) < 80),
            "{narrow:#?}"
        );
    }

    #[test]
    fn the_next_step_is_the_newest_runs_that_wants_one() {
        let mut passed = run("greeting", RunState::Passed, 3, (3, 3), 0.44);
        passed.merge_command = Some("git merge --ff-only roko/work/greeting".into());
        let interrupted = run("long", RunState::Interrupted, 1, (1, 4), 0.2);
        let runs = [
            run("now", RunState::Running, 0, (0, 2), 0.0),
            interrupted,
            passed,
        ];
        assert_eq!(
            next_step(&runs).as_deref(),
            Some("roko run plans/long --resume-plan")
        );
        assert_eq!(
            next_step(&[run("done", RunState::Passed, 3, (3, 3), 0.44)]),
            None
        );
    }

    #[test]
    fn a_workspace_with_no_runs_says_how_to_start() {
        let status = WorkspaceStatus {
            project: "empty".into(),
            ..WorkspaceStatus::default()
        };
        let text = lines(&status, Style::plain(), NOW);
        assert!(
            text.iter().any(|line| line.contains("No runs yet")),
            "{text:#?}"
        );
    }

    /// `roko status --json` carries what the text shows: each run the text
    /// lists, in the same order and state, and the command of its Next line.
    #[test]
    fn the_json_report_is_what_the_text_shows() {
        let mut greeting = run("greeting", RunState::Passed, 3, (3, 3), 0.4363);
        greeting.merge_command = Some("git merge --ff-only roko/work/greeting".into());
        let status = WorkspaceStatus {
            project: "greeting-app".into(),
            plans: 2,
            today_usd: 0.74,
            month_usd: 0.74,
            unpriced_calls: 1,
            ..listing(vec![
                run("broken", RunState::Failed, 2, (0, 1), 0.302),
                greeting,
            ])
        };
        let text = lines(&status, Style::plain(), NOW).join("\n");
        let json = serde_json::to_value(StatusReport::<()>::new(&status, None)).expect("json");

        assert_eq!(json["project"], "greeting-app", "{json}");
        let runs = json["runs"].as_array().expect("runs");
        assert_eq!(runs.len(), 2, "{json}");
        for (shown, entry) in runs.iter().zip(&status.runs) {
            assert_eq!(shown["plan_id"], entry.plan_id.as_str(), "{json}");
            assert!(text.contains(&entry.name), "{text}");
        }
        assert_eq!(runs[0]["state"], "failed", "{json}");
        assert_eq!(
            runs[0]["tasks"],
            serde_json::json!({"passed": 0, "total": 1})
        );
        assert_eq!(runs[1]["state"], "passed", "{json}");
        assert_eq!(
            runs[1]["merge_command"],
            "git merge --ff-only roko/work/greeting"
        );
        assert_eq!(json["unpriced_calls"], 1, "{json}");
        assert_eq!(json["next"], "roko diagnose broken", "{json}");
        assert!(text.contains("roko diagnose broken"), "{text}");
        assert!(json.get("details").is_none(), "{json}");

        let details = serde_json::json!({"gates": {"pass": 1, "fail": 0}});
        let json = serde_json::to_value(StatusReport::new(&status, Some(&details))).expect("json");
        assert_eq!(json["details"], details, "{json}");
    }

    /// PERF-06: `roko status` reads in full only the runs it lists, and says
    /// what reading every run says: the same lines, the runs it leaves out
    /// counted, and Next from the newest run that wants something, here one
    /// it doesn't list. `--json` lists every run.
    #[tokio::test]
    async fn status_reads_only_the_runs_it_lists() {
        let workspace = tempfile::tempdir().expect("tempdir");
        let root = workspace.path();
        // Eight plans, newest first: seven passed with nothing to merge, and
        // the oldest failed.
        for index in 0..8_i64 {
            let plan = format!("plan-{index}");
            let dir = root.join("plans").join(&plan);
            std::fs::create_dir_all(&dir).expect("plan dir");
            std::fs::write(
                dir.join("tasks.toml"),
                format!(
                    "[meta]\nplan = \"{plan}\"\n\n[[task]]\nid = \"T1\"\ntitle = \"One\"\n\
                     role = \"implementer\"\nfiles = [\"a.txt\"]\ndepends_on = []\n"
                ),
            )
            .expect("tasks.toml");
            let checkpoint = roko_fs::RokoLayout::for_project(root).graph_plan_dir(&plan);
            std::fs::create_dir_all(&checkpoint).expect("checkpoint dir");
            let manifest = serde_json::json!({
                "plan_id": plan,
                "run_id": format!("run-{index}"),
                "status": if index == 7 { "failed" } else { "succeeded" },
                "updated_at_ms": NOW - index * 60_000,
            });
            std::fs::write(checkpoint.join("checkpoint.json"), manifest.to_string())
                .expect("checkpoint");
        }

        let shown = collect_shown(root).await;
        assert_eq!(shown.runs.len(), SHOWN_RUNS);
        assert_eq!(shown.earlier_runs, 3);
        assert_eq!(shown.next.as_deref(), Some("roko diagnose plan-7"));
        let every = collect(root).await;
        assert_eq!(every.runs.len(), 8);
        assert_eq!(every.earlier_runs, 0);
        assert_eq!(
            lines(&shown, Style::plain(), NOW),
            lines(&every, Style::plain(), NOW)
        );
        let text = lines(&shown, Style::plain(), NOW).join("\n");
        assert!(text.contains("and 3 earlier"), "{text}");
        assert!(text.ends_with("Next  roko diagnose plan-7"), "{text}");
        let json = serde_json::to_value(StatusReport::<()>::new(&every, None)).expect("json");
        assert_eq!(json["runs"].as_array().map(Vec::len), Some(8), "{json}");
        assert_eq!(json["next"], "roko diagnose plan-7", "{json}");
        assert!(json.get("earlier_runs").is_none(), "{json}");
    }

    #[test]
    fn times_read_as_people_say_them() {
        assert_eq!(ago(NOW - 20_000, NOW), "just now");
        assert_eq!(ago(NOW - 12 * 60_000, NOW), "12 min ago");
    }
}
