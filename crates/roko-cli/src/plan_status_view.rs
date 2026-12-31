//! What `roko plan status <dir>` says (gap-5043c6), in roko's design system:
//! the plan, how its last run ended, when, and what it spent; its tasks as
//! the run's own table shows them, read from the run, so a task that failed
//! reads failed whatever its `tasks.toml` says (bug-5013e8); the plan check;
//! where the work went; and the one thing to do next, as a command to paste.
//!
//! [`PlanStatus`] is the one model: [`lines`] renders it, and
//! [`PlanStatus::report`] gives the same values for `--json` (CLI-01), each
//! task as the run left it with the status its `tasks.toml` authors beside
//! it. The run reads as `roko status --json` reads one: its state in
//! [`RunState`]'s words, its tasks and SPENT under the same keys.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use serde::Serialize;

use crate::commands::diagnose::{self, DiagnoseReport};
use crate::graph_checkpoint::{GraphCheckpointStatus, RecordedBatchDelivery};
use crate::graph_execution::delivery::DeliveryBuildTrees;
use crate::graph_execution::run_view::{
    self, PlanCheckRow, PlanTasks, RunHeader, RunModel, TaskState,
};
use crate::status_view::RunState;
use crate::task_parser::TasksFile;
use crate::term_style::{self, Glyph, Role, Style};

/// What `roko plan status` reports of one plan.
#[derive(Debug)]
pub struct PlanStatus {
    /// The plan's id.
    pub plan_id: String,
    /// Its directory, as the person types it: what `roko run` takes.
    pub dir: String,
    /// Its tasks, id and title, from its `tasks.toml`.
    pub tasks: Vec<(String, String)>,
    /// Each task's status as its `tasks.toml` authors it, by id: a run never
    /// changes it (gap-082a14).
    pub authored: BTreeMap<String, String>,
    /// Its last run, as `roko diagnose` reports it; `None` when it never ran.
    pub run: Option<DiagnoseReport>,
    /// Where the run delivered the work.
    pub delivery: Option<RecordedBatchDelivery>,
    /// The command that takes the delivered work into the checkout, while
    /// the checkout doesn't have it.
    pub merge_command: Option<String>,
}

/// A run's four readings as values (gap-9bfb4e): what the header prints and
/// `--json` gives.
struct Readings {
    /// Its tasks that passed, and all of them.
    tasks: (usize, usize),
    /// TIME.
    time: Option<std::time::Duration>,
    /// SPENT.
    spent_usd: Option<f64>,
    /// What it may spend.
    cap_usd: Option<f64>,
    /// CHECKS: those that passed, and all of them; `None` when the plan has
    /// none.
    checks: Option<(u32, u32)>,
}

impl PlanStatus {
    /// Plan `plan_id`, whose `tasks.toml` in `plan_dir` is `tasks`, and its
    /// last run in `workdir`.
    pub async fn collect(
        workdir: &Path,
        plan_dir: &Path,
        plan_id: &str,
        tasks: &TasksFile,
    ) -> Self {
        let authored = tasks
            .tasks
            .iter()
            .map(|task| (task.id.clone(), task.status.clone()))
            .collect();
        let tasks = tasks
            .tasks
            .iter()
            .map(|task| (task.id.clone(), task.title.clone()))
            .collect();
        let checkpointed = crate::graph_checkpoint::inspect_canonical_checkpoint(workdir, plan_id)
            .ok()
            .flatten()
            .is_some();
        let run = checkpointed
            .then(|| diagnose::build_report(workdir, plan_id, false).ok())
            .flatten();
        let delivery = crate::graph_checkpoint::recorded_batch_delivery(workdir, plan_id);
        let merge_command = match &delivery {
            Some(delivery) => {
                crate::graph_execution::batch::merge_command(workdir, &delivery.branch).await
            }
            None => None,
        };
        Self {
            plan_id: plan_id.to_string(),
            dir: plan_dir
                .strip_prefix(workdir)
                .unwrap_or(plan_dir)
                .display()
                .to_string(),
            tasks,
            authored,
            run,
            delivery,
            merge_command,
        }
    }

    fn status(&self) -> Option<GraphCheckpointStatus> {
        self.run
            .as_ref()
            .and_then(|run| run.graph_run.as_ref())
            .map(|run| run.checkpoint_status)
    }

    /// The task table: the run's, or every task waiting for a plan that
    /// never ran, with the plan check the delivery ran.
    fn model(&self, now: Instant) -> RunModel {
        let mut model = match &self.run {
            Some(run) if !run.tasks.is_empty() => diagnose::run_model(run, now),
            _ => RunModel::new(
                RunHeader {
                    plans: vec![PlanTasks {
                        plan_id: self.plan_id.clone(),
                        tasks: self.tasks.clone(),
                    }],
                    parallel: 1,
                    ..RunHeader::default()
                },
                now,
            ),
        };
        let checks: Vec<&crate::graph_execution::delivery::DeliveryCheck> = self
            .delivery
            .iter()
            .flat_map(|delivery| &delivery.checks)
            .collect();
        if model.plan_checks.is_empty() && !checks.is_empty() {
            let commands: Vec<&str> = checks.iter().map(|check| check.command.as_str()).collect();
            let elapsed = checks
                .iter()
                .map(|check| std::time::Duration::from_millis(check.duration_ms))
                .sum();
            model.plan_checks.push(PlanCheckRow::recorded(
                &self.plan_id,
                "plan check",
                &commands.join(" && "),
                TaskState::Passed,
                None,
                Some(elapsed),
            ));
        }
        model
    }

    /// The run's four readings by the rule every surface shares, the design
    /// system's §4.8 (gap-9bfb4e): its tasks, TIME, SPENT of its cap, and
    /// CHECKS. `None` for a plan that never ran.
    fn reading_values(&self) -> Option<Readings> {
        let report = self.run.as_ref()?;
        let run = report.graph_run.as_ref()?;
        let readings = report.readings.as_ref();
        let checks = readings.and_then(|readings| {
            // The plan's own checks count once its check reports; a plan
            // with none written has the one its delivery ran. Until the
            // delivery records the check, the check's end says how it went
            // (bug-80c642).
            let checks = self
                .delivery
                .as_ref()
                .map_or(&[][..], |delivery| delivery.checks.as_slice());
            let ended = report
                .plan_check_finished
                .as_ref()
                .filter(|check| checks.is_empty() && check.over);
            let own = if checks.is_empty() && ended.is_none() {
                readings.plan_checks
            } else {
                readings.plan_checks.max(1)
            };
            let all = readings.checks_total - readings.plan_checks + own;
            let own_passed = match ended {
                Some(check) => check.passed,
                None => !checks.is_empty() && checks.iter().all(|check| check.exit_code == Some(0)),
            };
            let passed = readings.checks_passed + if own_passed { own } else { 0 };
            (all > 0).then_some((passed, all))
        });
        Some(Readings {
            tasks: run.tasks,
            time: readings.and_then(|readings| readings.time),
            spent_usd: readings
                .and_then(|readings| readings.spent_usd)
                .or(run.spent_usd),
            cap_usd: readings.and_then(|readings| readings.cap_usd),
            checks,
        })
    }

    /// The run's readings as the header prints them, `2/5 tasks · 4m 05s ·
    /// $0.84 of $3.00 · 7/14 checks`. `None` for a plan that never ran.
    fn readings(&self, style: Style) -> Option<String> {
        let readings = self.reading_values()?;
        let (done, all) = readings.tasks;
        let mut parts = vec![format!(
            "{} {}",
            style.bold(format!("{done}/{all}")),
            if all == 1 { "task" } else { "tasks" }
        )];
        if let Some(time) = readings.time {
            parts.push(style.bold(run_time(time)));
        }
        if let Some(spent) = readings.spent_usd {
            let money = style.bold(term_style::money(spent));
            parts.push(match readings.cap_usd {
                Some(cap) => format!("{money} of {}", term_style::money(cap)),
                None => money,
            });
        }
        if let Some((passed, all)) = readings.checks {
            parts.push(format!(
                "{} {}",
                style.bold(format!("{passed}/{all}")),
                if all == 1 { "check" } else { "checks" }
            ));
        }
        let dot = format!(" {} ", style.glyph(Glyph::Dot));
        Some(parts.join(&dot))
    }

    /// What `--json` prints: what [`lines`] renders, as values (CLI-01).
    #[must_use]
    pub fn report(&self) -> PlanStatusReport {
        let now = Instant::now();
        let model = self.model(now);
        let run = self
            .run
            .as_ref()
            .and_then(|report| report.graph_run.as_ref())
            .zip(self.reading_values())
            .map(|(run, readings)| RunReport {
                run_id: run.run_id.clone(),
                state: RunState::from(run.checkpoint_status),
                at_ms: run
                    .updated_at
                    .as_deref()
                    .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                    .map(|at| at.timestamp_millis()),
                tasks: Count::of(readings.tasks),
                time_ms: readings.time.map(|time| millis(time.as_millis())),
                spent_usd: readings.spent_usd,
                cap_usd: readings.cap_usd,
                checks: readings
                    .checks
                    .map(|(passed, all)| Count::of((passed as usize, all as usize))),
                priced_as: run.priced_as.clone(),
            });
        PlanStatusReport {
            plan_id: self.plan_id.clone(),
            dir: self.dir.clone(),
            run,
            tasks: model
                .tasks
                .iter()
                .map(|row| TaskReport {
                    id: row.id.clone(),
                    title: row.title.clone(),
                    state: row.state,
                    authored_status: self.authored.get(&row.id).cloned(),
                    tries: row.try_no,
                    time_ms: row.elapsed(now).map(|time| millis(time.as_millis())),
                    spent_usd: row.spent(),
                    failed_check: row.failed_check.clone(),
                    failure: row.failure.clone(),
                })
                .collect(),
            plan_check: model.plan_checks.first().map(|check| PlanCheckReport {
                command: check.command.clone(),
                state: check.state,
                reason: check.reason.clone(),
            }),
            delivery: self.delivery.as_ref().map(|delivery| DeliveryReport {
                branch: delivery.branch.clone(),
                merge_commit: delivery.merge_commit.clone(),
                partial: delivery.partial,
                merge_command: self.merge_command.clone(),
                checks: delivery
                    .checks
                    .iter()
                    .map(|check| DeliveryCheckReport {
                        command: check.command.clone(),
                        source: check.source.clone(),
                        exit_code: check.exit_code,
                    })
                    .collect(),
                check_log: delivery.check_log.clone(),
                build_trees: delivery.build_trees.clone(),
            }),
            next: self.next_step(),
        }
    }

    /// The one thing to do next: diagnose a failure, carry on after a stop,
    /// merge delivered work, or run a plan that never ran.
    #[must_use]
    pub fn next_step(&self) -> Option<String> {
        match self.status() {
            None => Some(format!("roko run {}", self.dir)),
            Some(GraphCheckpointStatus::Failed) => Some(format!("roko diagnose {}", self.plan_id)),
            Some(GraphCheckpointStatus::Interrupted | GraphCheckpointStatus::Cancelled) => {
                Some(format!("roko run {} --resume-plan", self.dir))
            }
            Some(GraphCheckpointStatus::Succeeded | GraphCheckpointStatus::Unverified) => {
                self.merge_command.clone()
            }
            Some(GraphCheckpointStatus::Running) => Some("roko dashboard".to_string()),
        }
    }
}

/// What `roko plan status <dir> --json` prints: [`PlanStatus`]'s values, as
/// [`lines`] renders them (CLI-01).
#[derive(Debug, Serialize)]
pub struct PlanStatusReport {
    /// The plan's id.
    pub plan_id: String,
    /// Its directory, as the person types it: what `roko run` takes.
    pub dir: String,
    /// Its last run; `None` when it never ran.
    pub run: Option<RunReport>,
    /// Its tasks, in plan order, as the run left them.
    pub tasks: Vec<TaskReport>,
    /// The plan check, once it started.
    pub plan_check: Option<PlanCheckReport>,
    /// Where the run delivered the work.
    pub delivery: Option<DeliveryReport>,
    /// The command the Next line shows.
    pub next: Option<String>,
}

/// A plan's last run: what `roko status --json` gives a run, under the same
/// keys (`state`, `at_ms`, `tasks`, `spent_usd`, `priced_as`), with the other
/// readings the header shows (gap-9bfb4e).
#[derive(Debug, Serialize)]
pub struct RunReport {
    /// The run's id.
    pub run_id: String,
    /// How it stands.
    pub state: RunState,
    /// When it last changed, as Unix milliseconds.
    pub at_ms: Option<i64>,
    /// Its tasks that passed, and all of them.
    pub tasks: Count,
    /// TIME, in milliseconds; `None` when nothing says.
    pub time_ms: Option<u64>,
    /// SPENT; `None` when its cost ledger can't be read.
    pub spent_usd: Option<f64>,
    /// What it may spend, when its manifest says.
    pub cap_usd: Option<f64>,
    /// CHECKS: those that passed, and all the plan has; `None` when it has
    /// none.
    pub checks: Option<Count>,
    /// The models whose rates estimated some of its calls: its SPENT holds
    /// estimates when this names any (gap-fc9855).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub priced_as: Vec<String>,
}

/// How many passed, of all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Count {
    /// Those that passed.
    pub passed: usize,
    /// All of them.
    pub total: usize,
}

impl Count {
    const fn of((passed, total): (usize, usize)) -> Self {
        Self { passed, total }
    }
}

/// One task as the run left it, as its row shows it.
#[derive(Debug, Serialize)]
pub struct TaskReport {
    /// Its id.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Where the run left it: `waiting`, `running`, `passed`,
    /// `not_checked`, `failed`, `skipped` (it did not run) or `stopped`.
    pub state: TaskState,
    /// Its status as its `tasks.toml` authors it, which a run never changes
    /// (gap-082a14); `None` for a task the run recorded that `tasks.toml`
    /// doesn't list.
    pub authored_status: Option<String>,
    /// How many tries it had.
    pub tries: u32,
    /// How long its tries took, in milliseconds.
    pub time_ms: Option<u64>,
    /// What its tries spent.
    pub spent_usd: f64,
    /// The check its last failed try failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed_check: Option<String>,
    /// Why it failed, or did not run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

/// The plan's whole-plan check, as its row shows it.
#[derive(Debug, Serialize)]
pub struct PlanCheckReport {
    /// The command it runs; empty when the record keeps none.
    pub command: String,
    /// Where it stands.
    pub state: TaskState,
    /// Why it failed, when it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Where the run delivered the work, and how to take it into the checkout:
/// its branch and merge, the whole-plan checks it ran (backlog 3111) and
/// what they started from, such as a cold check (bug-2f70cd).
#[derive(Debug, Serialize)]
pub struct DeliveryReport {
    /// The run's batch branch.
    pub branch: String,
    /// The batch commit that delivered the work.
    pub merge_commit: String,
    /// Whether it delivered only the tasks that passed (bug-74164c).
    pub partial: bool,
    /// The command that takes the work into the checkout, while the
    /// checkout doesn't have it.
    pub merge_command: Option<String>,
    /// The whole-plan checks it ran.
    pub checks: Vec<DeliveryCheckReport>,
    /// The log of everything they wrote.
    pub check_log: Option<String>,
    /// What they started from.
    pub build_trees: Option<DeliveryBuildTrees>,
}

/// One command of the delivery's whole-plan check.
#[derive(Debug, Serialize)]
pub struct DeliveryCheckReport {
    /// Its shell command.
    pub command: String,
    /// Where it came from: `authored`, `cargo-default` or `default`.
    pub source: String,
    /// Its exit code; `None` when a signal ended it.
    pub exit_code: Option<i32>,
}

/// `millis` as a JSON count of milliseconds.
fn millis(millis: u128) -> u64 {
    u64::try_from(millis).unwrap_or(u64::MAX)
}

/// A run's TIME in whole seconds, rounded down (gap-9bfb4e): `42s`, then
/// `4m 05s` and `1h 12m`.
fn run_time(elapsed: std::time::Duration) -> String {
    let secs = elapsed.as_secs();
    if secs < 60 {
        format!("{secs}s")
    } else {
        term_style::duration(std::time::Duration::from_secs(secs))
    }
}

/// What `roko plan status` prints, at `now_ms`.
#[must_use]
pub fn lines(status: &PlanStatus, style: Style, now_ms: i64) -> Vec<String> {
    let dot = format!(" {} ", style.glyph(Glyph::Dot));
    let mut facts = vec![status.dir.clone()];
    match status.run.as_ref().and_then(|run| run.graph_run.as_ref()) {
        Some(run) => {
            let state = match run.checkpoint_status {
                GraphCheckpointStatus::Running => "running",
                GraphCheckpointStatus::Succeeded => "done",
                GraphCheckpointStatus::Unverified => "not checked",
                GraphCheckpointStatus::Failed => "failed",
                GraphCheckpointStatus::Cancelled => "stopped",
                GraphCheckpointStatus::Interrupted => "interrupted",
            };
            let at = run
                .updated_at
                .as_deref()
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                .map(|at| at.timestamp_millis());
            facts.push(match at {
                Some(at) if run.checkpoint_status != GraphCheckpointStatus::Running => {
                    format!("{state} {}", crate::status_view::ago(at, now_ms))
                }
                _ => state.to_string(),
            });
        }
        None => {
            facts.push("not run yet".to_string());
            facts.push(term_style::plural(status.tasks.len(), "task", "tasks"));
        }
    }
    let title = format!("plan {}", style.bold(&status.plan_id));
    let mut out = term_style::header(style, &title, &facts.join(&dot));
    // The run's four readings, under the header, as the glass shows them
    // (gap-9bfb4e).
    if let Some(readings) = status.readings(style) {
        out.insert(2, format!("  {readings}"));
        // A spend that holds estimates says so; its number is SPENT's
        // (gap-fc9855).
        if let Some(note) = status
            .run
            .as_ref()
            .and_then(|report| report.graph_run.as_ref())
            .and_then(|run| crate::status_view::estimate_note(&run.priced_as))
        {
            out.insert(3, format!("  {}", style.paint(Role::Dim, note)));
        }
    }
    let now = Instant::now();
    out.extend(run_view::table_lines(
        &status.model(now),
        style,
        now,
        0,
        false,
    ));
    if status.tasks.is_empty() {
        out.push(format!("  {}", style.paint(Role::Dim, "It has no tasks.")));
    }
    if let Some(delivery) = &status.delivery {
        // Next names the branch when there is work to merge.
        let mut said = match &status.merge_command {
            Some(_) => "The work is on its own branch, not merged yet.".to_string(),
            None => format!("The work was delivered on {}.", delivery.branch),
        };
        if delivery.partial {
            said.push_str(" Only the tasks that passed are in it.");
        }
        out.push(String::new());
        let lines = if style.live() {
            term_style::wrap(&said, style.width().saturating_sub(3))
        } else {
            vec![said]
        };
        for line in lines {
            out.push(format!("  {}", style.paint(Role::Dim, line)));
        }
    }
    if let Some(next) = status.next_step() {
        out.extend(term_style::next_lines(style, &next));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    use roko_core::{Body, Kind, Signal};
    use roko_fs::RokoLayout;
    use roko_graph::cells::task_executor::TaskGateVerdict;
    use roko_learn::telemetry::{
        AttemptIdentity, AttemptKey, AttemptOpenRecord, AttemptOutcome, AttemptVerdictRecord,
        TelemetryWriter, TelemetryWriterConfig, VerifyStepVerdict,
    };

    use crate::graph_checkpoint::{
        CommittedHold, GraphCostLedgerCheckpoint, start_plan_checkpoint,
    };
    use crate::runner::plan_loader::Plan;
    use crate::task_parser::TasksFile;

    const TASKS: &str = r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Write the parser"
role = "implementer"
files = ["parser.py"]
depends_on = []
verify = [{ phase = "imports", command = "python3 -c 'import parser'" }]

[[task]]
id = "T2"
title = "Wire the parser"
role = "implementer"
files = ["cli.py"]
depends_on = ["T1"]
verify = [{ phase = "runs", command = "python3 cli.py" }]

[[task]]
id = "T3"
title = "Document the parser"
role = "implementer"
files = ["README.md"]
depends_on = ["T2"]
verify = [{ phase = "usage", command = "grep -q parser README.md" }]
"#;

    /// A run of plan `demo` that ended `status`: T1 passed on one try; T2
    /// failed check `runs` on each of its `t2_tries`; T3 never ran.
    fn demo_run(status: GraphCheckpointStatus, t2_tries: u32) -> tempfile::TempDir {
        let workspace = tempfile::tempdir().expect("tempdir");
        let root = workspace.path();
        let dir = root.join("plans/demo");
        std::fs::create_dir_all(&dir).expect("plan dir");
        std::fs::write(dir.join("tasks.toml"), TASKS).expect("tasks.toml");
        let plan = Plan {
            id: "demo".to_string(),
            tasks: TasksFile::parse(&dir.join("tasks.toml")).expect("parse tasks.toml"),
            dir,
        };
        let mut checkpoint = start_plan_checkpoint(root, &plan).expect("checkpoint");
        let mut output = vec![
            Signal::builder(Kind::AgentOutput)
                .body(Body::text("done"))
                .build(),
        ];
        TaskGateVerdict::Passed.stamp(&mut output);
        checkpoint
            .take_recorder()
            .record("demo", "T1", 0, output)
            .expect("record T1");
        checkpoint
            .take_cost_ledger()
            .persist(410_000, 0, Vec::new())
            .expect("cost ledger");
        let run_id = checkpoint.run_id().to_string();
        checkpoint.finish_with_status(status).expect("finish");

        let verdict = |task: &str, attempt: u32, outcome, failed: Option<&str>| {
            let key = AttemptKey::new(run_id.as_str(), "demo", task, attempt);
            let mut verdict =
                AttemptVerdictRecord::settle(AttemptIdentity::new(&key), outcome, true);
            let started = 1_794_476_000_000 + i64::from(attempt) * 10_000;
            verdict.executed.model_dispatched = Some("glm-4.7".to_string());
            verdict.timing.attempt_started_at = Some(started);
            verdict.timing.settled_at = Some(started + 4_500);
            verdict.cost.billed_usd = Some(0.1);
            verdict.steps = failed
                .map(|rung| VerifyStepVerdict {
                    rung: rung.to_string(),
                    passed: Some(false),
                    exit_code: Some(1),
                    ..VerifyStepVerdict::default()
                })
                .into_iter()
                .collect();
            verdict
        };
        let writer = TelemetryWriter::spawn(
            &RokoLayout::for_project(root).run_dir(&run_id),
            TelemetryWriterConfig::default(),
        )
        .expect("spawn writer");
        assert!(writer.submit(verdict("T1", 1, AttemptOutcome::Passed, None)));
        for attempt in 1..=t2_tries {
            let failed = Some("custom:runs");
            assert!(writer.submit(verdict("T2", attempt, AttemptOutcome::GateFailed, failed)));
        }
        assert_eq!(writer.close().written, 1 + u64::from(t2_tries));
        workspace
    }

    async fn status_of(root: &Path) -> PlanStatus {
        let tasks =
            TasksFile::parse(&root.join("plans/demo/tasks.toml")).expect("parse tasks.toml");
        PlanStatus::collect(root, &root.join("plans/demo"), "demo", &tasks).await
    }

    fn text_of(status: &PlanStatus) -> String {
        let at = status
            .run
            .as_ref()
            .and_then(|run| run.graph_run.as_ref())
            .and_then(|run| run.updated_at.as_deref())
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map_or(0, |at| at.timestamp_millis());
        lines(status, Style::plain(), at + 180_000).join("\n")
    }

    /// bug-5013e8: each task's row says what the run did with it, whatever
    /// its tasks.toml says: a task that failed reads failed, with its tries
    /// and the check it failed; a task that passed reads passed, also in a
    /// run that stopped later; one that waited on a failure did not run.
    /// Next diagnoses a failure and carries on after a stop. A plan that
    /// never ran waits, and Next runs it.
    #[tokio::test]
    async fn plan_status_rows_say_what_the_run_did() {
        let workspace = demo_run(GraphCheckpointStatus::Failed, 2);
        let text = text_of(&status_of(workspace.path()).await);
        assert!(text.contains("\n  ✓ task 1  Write the parser "), "{text}");
        assert!(text.contains("\n  ✗ task 2  Wire the parser "), "{text}");
        assert!(text.contains("check runs failed"), "{text}");
        assert!(
            text.contains("\n  ⊘ task 3  Document the parser "),
            "{text}"
        );
        assert!(!text.contains("ready"), "{text}");
        insta::assert_snapshot!("plan_status_failed", text);

        let workspace = demo_run(GraphCheckpointStatus::Interrupted, 1);
        let text = text_of(&status_of(workspace.path()).await);
        assert!(text.contains("\n  ✓ task 1  Write the parser "), "{text}");
        assert!(text.contains("\n  ■ task 2  Wire the parser "), "{text}");
        assert!(
            text.contains("\n  ○ task 3  Document the parser "),
            "{text}"
        );
        assert!(
            text.ends_with("\n  Next  roko run plans/demo --resume-plan"),
            "{text}"
        );

        let workspace = tempfile::tempdir().expect("tempdir");
        let dir = workspace.path().join("plans/demo");
        std::fs::create_dir_all(&dir).expect("plan dir");
        std::fs::write(dir.join("tasks.toml"), TASKS).expect("tasks.toml");
        let text = text_of(&status_of(workspace.path()).await);
        assert!(
            text.contains("plans/demo · not run yet · 3 tasks"),
            "{text}"
        );
        assert_eq!(text.matches("waiting").count(), 3, "{text}");
        assert!(text.ends_with("\n  Next  roko run plans/demo"), "{text}");
    }

    /// CLI-01: `--json` says what the text says (bug-5013e8 for its rows):
    /// each task as the run left it, whatever its tasks.toml says, beside
    /// what tasks.toml says; the run in `roko status --json`'s words and
    /// keys; and Next. A plan that never ran has no run, and its tasks wait.
    #[tokio::test]
    async fn plan_status_json_says_what_the_text_says() {
        let workspace = demo_run(GraphCheckpointStatus::Failed, 2);
        let status = status_of(workspace.path()).await;
        let json = serde_json::to_value(status.report()).expect("plan status --json");
        let tasks = json["tasks"].as_array().expect("tasks");
        let rows: Vec<(&str, &str, &str)> = tasks
            .iter()
            .map(|task| {
                (
                    task["id"].as_str().unwrap_or_default(),
                    task["state"].as_str().unwrap_or_default(),
                    task["authored_status"].as_str().unwrap_or_default(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("T1", "passed", "ready"),
                ("T2", "failed", "ready"),
                ("T3", "skipped", "ready")
            ],
            "{json:#}"
        );
        assert_eq!(tasks[1]["tries"], 2, "{json:#}");
        assert_eq!(tasks[1]["failed_check"], "runs", "{json:#}");
        // A task that never ran spent nothing, not -0.
        assert_eq!(tasks[2]["spent_usd"].to_string(), "0.0", "{json:#}");
        assert_eq!(json["run"]["state"], "failed", "{json:#}");
        assert_eq!(
            json["run"]["tasks"],
            serde_json::json!({"passed": 1, "total": 3}),
            "{json:#}"
        );
        assert_eq!(json["run"]["spent_usd"], 0.41, "{json:#}");
        assert_eq!(json["next"], "roko diagnose demo", "{json:#}");
        let text = text_of(&status);
        assert!(text.contains("1/3 tasks"), "{text}");
        assert!(text.contains("$0.41"), "{text}");
        assert!(text.ends_with("Next  roko diagnose demo"), "{text}");

        let workspace = tempfile::tempdir().expect("tempdir");
        let dir = workspace.path().join("plans/demo");
        std::fs::create_dir_all(&dir).expect("plan dir");
        std::fs::write(dir.join("tasks.toml"), TASKS).expect("tasks.toml");
        let json = serde_json::to_value(status_of(workspace.path()).await.report())
            .expect("plan status --json");
        assert!(json["run"].is_null(), "{json:#}");
        assert!(
            json["tasks"]
                .as_array()
                .expect("tasks")
                .iter()
                .all(|task| task["state"] == "waiting"),
            "{json:#}"
        );
        assert_eq!(json["next"], "roko run plans/demo", "{json:#}");
    }

    /// gap-20ab07, CLI-01: `--json` gives the run's state from its
    /// checkpoint, whatever its tasks.toml says, in `roko status --json`'s
    /// words: an interrupted run reads interrupted, a cancelled one stopped.
    #[tokio::test]
    async fn plan_status_json_reads_the_runs_state_in_status_words() {
        for (status, state) in [
            (GraphCheckpointStatus::Interrupted, "interrupted"),
            (GraphCheckpointStatus::Cancelled, "stopped"),
            (GraphCheckpointStatus::Succeeded, "passed"),
            (GraphCheckpointStatus::Unverified, "not_checked"),
            (GraphCheckpointStatus::Failed, "failed"),
        ] {
            let workspace = demo_run(status, 1);
            let json = serde_json::to_value(status_of(workspace.path()).await.report())
                .expect("plan status --json");
            assert_eq!(json["run"]["state"], state, "{status:?}: {json:#}");
        }
    }

    /// A run of plan `demo` that is still going, holding the runner lock as a
    /// live run does: each task in `passed` passed on one try. Returns the
    /// run's id and the lock.
    fn running_run(
        passed: &[&str],
    ) -> (
        tempfile::TempDir,
        String,
        crate::workspace_lock::WorkspaceLockGuard,
    ) {
        run_of(passed, GraphCheckpointStatus::Running)
    }

    /// [`running_run`], its checkpoint left `status`, with $0.15 committed.
    fn run_of(
        passed: &[&str],
        status: GraphCheckpointStatus,
    ) -> (
        tempfile::TempDir,
        String,
        crate::workspace_lock::WorkspaceLockGuard,
    ) {
        let (workspace, run_id, lock, _ledger) = run_with_ledger(passed, status);
        (workspace, run_id, lock)
    }

    /// [`run_of`], with the run's cost ledger, which commits to its
    /// checkpoint as the run's own does.
    fn run_with_ledger(
        passed: &[&str],
        status: GraphCheckpointStatus,
    ) -> (
        tempfile::TempDir,
        String,
        crate::workspace_lock::WorkspaceLockGuard,
        GraphCostLedgerCheckpoint,
    ) {
        let recorded: Vec<(&str, TaskGateVerdict)> = passed
            .iter()
            .map(|&task| (task, TaskGateVerdict::Passed))
            .collect();
        run_with_verdicts(&recorded, status)
    }

    /// [`run_with_ledger`], each task in `recorded` settled on one try with
    /// its verdict.
    fn run_with_verdicts(
        recorded: &[(&str, TaskGateVerdict)],
        status: GraphCheckpointStatus,
    ) -> (
        tempfile::TempDir,
        String,
        crate::workspace_lock::WorkspaceLockGuard,
        GraphCostLedgerCheckpoint,
    ) {
        let workspace = tempfile::tempdir().expect("tempdir");
        let root = workspace.path();
        let dir = root.join("plans/demo");
        std::fs::create_dir_all(&dir).expect("plan dir");
        std::fs::write(dir.join("tasks.toml"), TASKS).expect("tasks.toml");
        let plan = Plan {
            id: "demo".to_string(),
            tasks: TasksFile::parse(&dir.join("tasks.toml")).expect("parse tasks.toml"),
            dir,
        };
        let mut checkpoint = start_plan_checkpoint(root, &plan).expect("checkpoint");
        let mut recorder = checkpoint.take_recorder();
        for &(task, verdict) in recorded {
            let mut output = vec![
                Signal::builder(Kind::AgentOutput)
                    .body(Body::text("done"))
                    .build(),
            ];
            verdict.stamp(&mut output);
            recorder.record("demo", task, 0, output).expect("record");
        }
        drop(recorder);
        let ledger = checkpoint.take_cost_ledger();
        ledger.persist(150_000, 0, Vec::new()).expect("cost ledger");
        checkpoint
            .finish_with_status(status)
            .expect("commit the checkpoint");
        let run_id = checkpoint.run_id().to_string();
        let writer = TelemetryWriter::spawn(
            &RokoLayout::for_project(root).run_dir(&run_id),
            TelemetryWriterConfig::default(),
        )
        .expect("spawn writer");
        for &(task, verdict) in recorded {
            let key = AttemptKey::new(run_id.as_str(), "demo", task, 1);
            let outcome = match verdict {
                TaskGateVerdict::Passed | TaskGateVerdict::PassedWithPreexistingFailures => {
                    AttemptOutcome::Passed
                }
                TaskGateVerdict::AlreadySatisfied => AttemptOutcome::AlreadySatisfied,
                TaskGateVerdict::Unverified => AttemptOutcome::Unverified,
                TaskGateVerdict::ForcedAccept => AttemptOutcome::ForcedAccept,
            };
            let verdict = AttemptVerdictRecord::settle(AttemptIdentity::new(&key), outcome, true);
            assert!(writer.submit(verdict));
        }
        writer.close();
        let lock = crate::workspace_lock::acquire_runner_lock(&root.join(".roko"))
            .expect("the runner lock");
        (workspace, run_id, lock, ledger)
    }

    /// bug-addd24: while the run goes, a task whose try started reads
    /// running, with how long it has run, though nothing of the try has
    /// settled; a later try says which it is. Once every task passed, the
    /// plan check the run started reads checking until it finishes.
    #[tokio::test]
    async fn plan_status_shows_what_is_running() {
        let (workspace, run_id, _lock) = running_run(&["T1"]);
        let root = workspace.path();
        let run_dir = RokoLayout::for_project(root).run_dir(&run_id);
        let open = |task: &str, attempt: u32, ago_ms: i64| {
            let key = AttemptKey::new(run_id.as_str(), "demo", task, attempt);
            let started = chrono::Utc::now().timestamp_millis() - ago_ms;
            let writer = TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default())
                .expect("spawn writer");
            assert!(writer.submit(AttemptOpenRecord::new(AttemptIdentity::new(&key), started)));
            writer.close();
        };
        open("T2", 1, 40_000);
        let text = text_of(&status_of(root).await);
        assert!(
            text.contains("plans/demo · running\n  1/3 tasks · "),
            "{text}"
        );
        assert!(text.contains("\n  ✓ task 1  Write the parser "), "{text}");
        let row = |text: &str, label: &str| {
            text.lines()
                .find(|line| line.contains(label))
                .map(str::to_string)
                .unwrap_or_else(|| panic!("no row for {label}: {text}"))
        };
        let task2 = row(&text, "task 2");
        assert!(task2.contains("Wire the parser"), "{text}");
        assert!(task2.contains("running · 4"), "{text}");
        assert!(!task2.contains("try"), "{text}");
        let task3 = row(&text, "task 3");
        assert!(task3.contains("○ task 3  Document the parser"), "{text}");
        assert!(task3.ends_with("waiting"), "{text}");
        assert!(!text.contains("plan check"), "{text}");

        // Its first try settled as failed; the second is open.
        let writer = TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default())
            .expect("spawn writer");
        let key = AttemptKey::new(run_id.as_str(), "demo", "T2", 1);
        let failed = AttemptVerdictRecord::settle(
            AttemptIdentity::new(&key),
            AttemptOutcome::GateFailed,
            true,
        );
        assert!(writer.submit(failed));
        writer.close();
        open("T2", 2, 5_000);
        let text = text_of(&status_of(root).await);
        assert!(
            row(&text, "task 2").contains("try 2 · running · "),
            "{text}"
        );

        // Every task passed and the plan check runs, then finishes.
        let (workspace, run_id, _lock) = running_run(&["T1", "T2", "T3"]);
        let root = workspace.path();
        let paths = crate::runner::persist::PersistPaths::from_workdir(root).expect("paths");
        let event = |kind: &str| {
            let mut event = serde_json::json!({
                "type": kind,
                "plan_id": "demo",
                "stage": "regression",
                "step": 1,
                "steps": 1,
                "name": "grep",
                "scope": "command",
                "run_id": run_id,
                "ts_millis": chrono::Utc::now().timestamp_millis(),
            });
            if kind == "plan_check_started" {
                event["command"] = serde_json::json!("grep -q parser README.md");
                event["source"] = serde_json::json!("authored");
            } else {
                event["passed"] = serde_json::json!(true);
                event["exit_code"] = serde_json::json!(0);
                event["elapsed_ms"] = serde_json::json!(1_200);
            }
            crate::runner::persist::append_run_index_event(&paths, &run_id, &event, true)
                .expect("append to the run's event index");
        };
        event("plan_check_started");
        let text = text_of(&status_of(root).await);
        assert!(
            text.contains("plans/demo · running\n  3/3 tasks · "),
            "{text}"
        );
        let check = row(&text, "plan check");
        assert!(check.contains("grep -q parser README.md"), "{text}");
        assert!(check.ends_with("checking"), "{text}");

        event("plan_check_finished");
        let text = text_of(&status_of(root).await);
        assert!(!text.contains("checking"), "{text}");
        // bug-80c642: until its delivery is recorded, the check that passed
        // reads passed, and CHECKS counts it.
        let check = row(&text, "plan check");
        assert!(check.contains("✓ plan check"), "{text}");
        assert!(check.contains("grep -q parser README.md"), "{text}");
        let readings = text.lines().nth(2).expect("the readings line");
        assert!(readings.ends_with(" · 4/4 checks"), "{text}");
    }

    /// gap-9bfb4e, bug-7a62d9: the header gives the run's four readings as the glass
    /// does, by the rule every surface shares: its tasks; TIME from the run's
    /// start, when roko accepted it; SPENT, which counts what an open try has
    /// spent so far (its calls, as the cost ledger commits them), of the
    /// run's cap; and CHECKS, every check the plan has, fixed from the start,
    /// of which those passed. Once the run ends, TIME is its
    /// `run_completed.duration_ms`.
    /// gap-fc9855: a run some of whose calls were on a model roko has no
    /// price for, counted at the fallback rate, says so wherever its SPENT
    /// shows, and every surface reads the same number as without the
    /// estimate: `roko plan status` under its readings, `roko status` with a
    /// mark on the run's spend, and `roko diagnose` in its JSON.
    #[tokio::test]
    async fn every_view_marks_a_spend_that_holds_estimates() {
        let (workspace, run_id, _lock) = run_of(&["T1"], GraphCheckpointStatus::Succeeded);
        let root = workspace.path();
        let before = text_of(&status_of(root).await);
        let readings = before
            .lines()
            .nth(2)
            .expect("the readings line")
            .to_string();
        let note = "The spend includes estimates: calls on a model with no price, counted at \
                    the rates of claude-fable-5-1.";
        assert!(!before.contains(note), "{before}");

        let row = serde_json::json!({
            "attempt_key": format!("{run_id}:demo:T1:1"),
            "timestamp": chrono::Utc::now().to_rfc3339(),
            "model": "local-model", "provider": "local", "role": "implementer",
            "plan_id": "demo", "task_id": "T1", "complexity_band": "focused",
            "input_tokens": 1000, "output_tokens": 500, "cached_tokens": 0,
            "cost_usd": 0.035, "duration_ms": 1000, "success": true, "session_id": "",
            "priced": true, "priced_as": "claude-fable-5-1",
        });
        roko_core::io::append_jsonl(&RokoLayout::for_project(root).costs_path(), &row)
            .expect("the cost row");

        let text = text_of(&status_of(root).await);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[2], readings, "SPENT is the same number: {text}");
        assert_eq!(lines[3], format!("  {note}"), "{text}");

        let listed = crate::status_view::collect(root).await;
        let run = listed
            .runs
            .iter()
            .find(|run| run.plan_id == "demo")
            .expect("roko status lists the run");
        assert_eq!(run.priced_as, ["claude-fable-5-1"]);
        let shown = crate::status_view::lines(&listed, Style::plain(), 0).join("\n");
        let spent = format!("{}*", term_style::money(run.spent_usd));
        assert!(shown.contains(&spent), "{shown}");

        let report =
            crate::commands::diagnose::build_report(root, "demo", false).expect("diagnose report");
        assert_eq!(
            report.graph_run.as_ref().expect("a run").priced_as,
            ["claude-fable-5-1"]
        );
    }

    /// What each surface reads as the tasks of plan `demo`'s run, tasks that
    /// passed of all of them: `roko status` (and `roko show`), `roko plan
    /// status` (its header and `--json`), `roko diagnose --json`, `roko plan
    /// list` (whose rows serve's plan list sends), and the run's own view,
    /// fed the outcome roko publishes for each of `recorded`'s verdicts.
    async fn tasks_everywhere(
        root: &Path,
        recorded: &[(&str, TaskGateVerdict)],
    ) -> BTreeMap<&'static str, (usize, usize)> {
        let count = |json: &serde_json::Value| {
            let field = |name: &str| {
                usize::try_from(json[name].as_u64().expect("a count")).expect("a small count")
            };
            (field("passed"), field("total"))
        };
        let listed = crate::status_view::collect(root).await;
        let status = listed
            .runs
            .iter()
            .find(|run| run.plan_id == "demo")
            .expect("roko status lists the run")
            .tasks;
        let plan_status = status_of(root).await;
        let header = text_of(&plan_status)
            .lines()
            .nth(2)
            .and_then(|line| line.split_whitespace().next())
            .and_then(|tasks| tasks.split_once('/'))
            .map(|(passed, total)| {
                (
                    passed.parse().expect("a count"),
                    total.parse().expect("a count"),
                )
            })
            .expect("the readings line");
        let plan_json = serde_json::to_value(plan_status.report()).expect("plan status --json");
        let report =
            crate::commands::diagnose::build_report(root, "demo", false).expect("diagnose report");
        let diagnose_json = serde_json::to_value(&report).expect("diagnose --json");
        let listed_plan = crate::plan::summarize_discovered_plans(root)
            .expect("roko plan list")
            .into_iter()
            .find(|plan| plan.id == "demo")
            .expect("roko plan list lists the plan");
        let mut view = RunModel::new(
            RunHeader {
                plans: vec![PlanTasks {
                    plan_id: "demo".to_string(),
                    tasks: plan_status.tasks.clone(),
                }],
                parallel: 1,
                ..RunHeader::default()
            },
            Instant::now(),
        );
        for &(task, verdict) in recorded {
            let completed = roko_core::DashboardEvent::TaskCompleted {
                plan_id: "demo".to_string(),
                task_id: task.to_string(),
                outcome: crate::runner::graph_tui_bridge::completed_outcome(Some(verdict))
                    .to_string(),
            };
            view.apply(&completed, Instant::now());
        }
        BTreeMap::from([
            ("roko status", status),
            ("roko plan status", header),
            ("roko plan status --json", count(&plan_json["run"]["tasks"])),
            (
                "roko diagnose --json",
                count(&diagnose_json["run"]["tasks"]),
            ),
            (
                "roko plan list",
                (listed_plan.tasks_done, listed_plan.task_count),
            ),
            ("the run view", view.progress()),
        ])
    }

    /// bug-d7afee: a run's tasks read the same on every surface, by the one
    /// rule (TASKS, the design system's §4.8 reading beside TIME, SPENT and
    /// CHECKS): the plan's tasks whose last verdict passed (a pass, a pass
    /// over failures the run's base already had, or work that was already
    /// there) of all of them. A task that finished with no check judging it
    /// reads not checked and does not count, wherever it shows: here T2,
    /// beside T1, which passed, and T3, which never ran; then a run whose
    /// three tasks all finished unchecked. A plan someone revised after its
    /// run passed has a task that run never ran, which does not count either.
    #[tokio::test]
    async fn every_view_counts_a_runs_tasks_alike() {
        let alike = |read: &BTreeMap<&str, (usize, usize)>, expected: (usize, usize)| {
            for (surface, tasks) in read {
                assert_eq!(*tasks, expected, "{surface}: {read:?}");
            }
        };

        let recorded = [
            ("T1", TaskGateVerdict::Passed),
            ("T2", TaskGateVerdict::Unverified),
        ];
        let (workspace, ..) = run_with_verdicts(&recorded, GraphCheckpointStatus::Interrupted);
        alike(&tasks_everywhere(workspace.path(), &recorded).await, (1, 3));

        let recorded = [
            ("T1", TaskGateVerdict::Unverified),
            ("T2", TaskGateVerdict::Unverified),
            ("T3", TaskGateVerdict::Unverified),
        ];
        let (workspace, ..) = run_with_verdicts(&recorded, GraphCheckpointStatus::Unverified);
        let root = workspace.path();
        alike(&tasks_everywhere(root, &recorded).await, (0, 3));
        let text = text_of(&status_of(root).await);
        for task in ["task 1", "task 2", "task 3"] {
            let row = text.lines().find(|line| line.contains(task));
            assert!(
                row.is_some_and(|row| row.contains("not checked")),
                "{task}: {text}"
            );
        }

        let recorded = [
            ("T1", TaskGateVerdict::Passed),
            ("T2", TaskGateVerdict::PassedWithPreexistingFailures),
            ("T3", TaskGateVerdict::AlreadySatisfied),
        ];
        let (workspace, ..) = run_with_verdicts(&recorded, GraphCheckpointStatus::Succeeded);
        let root = workspace.path();
        alike(&tasks_everywhere(root, &recorded).await, (3, 3));
        let tasks = root.join("plans/demo/tasks.toml");
        let revised = format!(
            "{TASKS}\n[[task]]\nid = \"T4\"\ntitle = \"Test the parser\"\nrole = \
             \"implementer\"\nfiles = [\"test_parser.py\"]\ndepends_on = [\"T3\"]\nverify = \
             [{{ phase = \"test\", command = \"python3 -m pytest -q\" }}]\n"
        );
        std::fs::write(&tasks, revised).expect("revise tasks.toml");
        alike(&tasks_everywhere(root, &recorded).await, (3, 4));
    }

    #[tokio::test]
    async fn plan_status_reads_like_the_glass() {
        let (workspace, run_id, _lock, ledger) =
            run_with_ledger(&["T1"], GraphCheckpointStatus::Running);
        let root = workspace.path();
        let run_dir = RokoLayout::for_project(root).run_dir(&run_id);
        let now = chrono::Utc::now().timestamp_millis();
        // The run's manifest says what it may spend.
        let manifest = serde_json::json!({
            "schema_version": "roko.run_manifest/1",
            "run_id": run_id,
            "kind": "plan_run",
            "plan_ids": ["demo"],
            "invocations": [{
                "inv": 1,
                "started_at": chrono::Utc::now().to_rfc3339(),
                "pid": 0,
                "host": "elsewhere",
                "cap_micro_usd": 3_000_000,
            }],
        });
        std::fs::write(run_dir.join("manifest.json"), manifest.to_string()).expect("manifest");
        // T2's try started 40 s ago; its calls have cost $0.69 so far.
        let key = AttemptKey::new(run_id.as_str(), "demo", "T2", 1);
        let writer = TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default())
            .expect("spawn writer");
        assert!(writer.submit(AttemptOpenRecord::new(
            AttemptIdentity::new(&key),
            now - 40_000
        )));
        writer.close();
        let paths = crate::runner::persist::PersistPaths::from_workdir(root).expect("paths");
        let index = |event: serde_json::Value| {
            crate::runner::persist::append_run_index_event(&paths, &run_id, &event, true)
                .expect("append to the run's event index");
        };
        index(serde_json::json!({
            "type": "plan_set_loaded", "plans": [], "run_id": run_id, "ts_millis": now - 125_400,
        }));
        // Each call's cost: the ledger commits what the try has spent, then
        // the hub hears of the call.
        for (call, cost, spent_micro_usd) in [(1, 0.31, 310_000), (2, 0.69, 690_000)] {
            let hold = CommittedHold {
                attempt_key: Some(key.attempt_key()),
                spent_micro_usd,
                ..CommittedHold::default()
            };
            ledger
                .persist(150_000, spent_micro_usd, vec![hold])
                .expect("cost ledger");
            index(serde_json::json!({
                "type": "call_cost", "plan_id": "demo", "task_id": "T2", "attempt": 1,
                "call": call, "cost_usd": 0.3, "attempt_cost_usd": cost, "run_id": run_id,
                "ts_millis": now - 10_000,
            }));
        }

        let text = text_of(&status_of(root).await);
        let readings = text.lines().nth(2).expect("the readings line");
        assert!(readings.starts_with("  1/3 tasks · 2m 0"), "{text}");
        assert!(readings.contains(" · $0.84 of $3.00 · "), "{text}");
        assert!(readings.ends_with(" · 1/3 checks"), "{text}");
        // find-765147: `roko status` lists the run with the same SPENT, the
        // settled spend and the open try's calls from one commit.
        let workspace_status = crate::status_view::collect(root).await;
        let listed = workspace_status
            .runs
            .iter()
            .find(|run| run.plan_id == "demo")
            .expect("roko status lists the run");
        assert_eq!(term_style::money(listed.spent_usd), "$0.84");
        // find-765147, CLI-01: `roko diagnose --json` and `roko plan status
        // --json` give the run the same SPENT, where `roko status --json`
        // gives a run's, `spent_usd`; the plan's spend over its runs is
        // apart, and the cost ledger has no call of it here.
        let report =
            crate::commands::diagnose::build_report(root, "demo", false).expect("diagnose report");
        let json = serde_json::to_value(&report).expect("diagnose --json");
        let spent = |pointer: &str| json.pointer(pointer).and_then(serde_json::Value::as_f64);
        assert_eq!(
            spent("/run/spent_usd").map(term_style::money).as_deref(),
            Some("$0.84"),
            "{json}"
        );
        assert_eq!(spent("/total_cost_usd"), None, "{json}");
        let json =
            serde_json::to_value(status_of(root).await.report()).expect("plan status --json");
        assert_eq!(
            json.pointer("/run/spent_usd")
                .and_then(serde_json::Value::as_f64)
                .map(term_style::money)
                .as_deref(),
            Some("$0.84"),
            "{json}"
        );
        assert_eq!(json["run"]["cap_usd"], 3.0, "{json}");
        assert_eq!(
            json["run"]["checks"],
            serde_json::json!({"passed": 1, "total": 3}),
            "{json}"
        );

        // Every task passed and the run ended: TIME is the run's own.
        let (workspace, run_id, _lock) =
            run_of(&["T1", "T2", "T3"], GraphCheckpointStatus::Succeeded);
        let root = workspace.path();
        let paths = crate::runner::persist::PersistPaths::from_workdir(root).expect("paths");
        crate::runner::persist::append_run_index_event(
            &paths,
            &run_id,
            &serde_json::json!({
                "type": "run_completed", "duration_ms": 379_014, "outcome": "succeeded",
                "run_id": run_id, "ts_millis": now,
            }),
            true,
        )
        .expect("append to the run's event index");
        let text = text_of(&status_of(root).await);
        let readings = text.lines().nth(2).expect("the readings line");
        assert_eq!(
            readings, "  3/3 tasks · 6m 19s · $0.15 · 3/3 checks",
            "{text}"
        );
    }

    /// bug-29f52f, gap-1ac9eb: a resumed run's TIME counts every part, as its
    /// SPENT and CHECKS count the whole run (the design system's §4.8): each
    /// ended part's run time, which its invocation records, and the running
    /// part's time since roko accepted it. The time the run sat stopped
    /// between parts doesn't count. While a resume runs, its plan check is
    /// read from the event index its invocation names, the run id serve gave
    /// it. Phase 6's shape: three parts; the first one's events are under the
    /// run's own id, each resume's under its own.
    #[tokio::test]
    async fn a_resumed_runs_time_counts_every_part() {
        let rfc3339 = |ms: i64| {
            chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
                .expect("a time")
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        };
        // An invocation as the manifest records it: ended `(outcome, ms)`,
        // or still going. Its process counts as alive (another host).
        let part = |inv: u32, index_run_id: &str, started_ms: i64, end: Option<(&str, u64)>| {
            let mut part = serde_json::json!({
                "inv": inv,
                "started_at": rfc3339(started_ms),
                "resumed": inv > 1,
                "pid": 0,
                "host": "elsewhere",
                "index_run_id": index_run_id,
            });
            if let Some((outcome, ms)) = end {
                part["ended_at"] = serde_json::json!(rfc3339(started_ms + ms as i64));
                part["outcome"] = serde_json::json!(outcome);
                part["duration_ms"] = serde_json::json!(ms);
            }
            part
        };
        let write_manifest = |root: &Path, run_id: &str, parts: Vec<serde_json::Value>| {
            let manifest = serde_json::json!({
                "schema_version": "roko.run_manifest/1",
                "run_id": run_id,
                "kind": "plan_run",
                "plan_ids": ["demo"],
                "invocations": parts,
            });
            std::fs::write(
                RokoLayout::for_project(root)
                    .run_dir(run_id)
                    .join("manifest.json"),
                manifest.to_string(),
            )
            .expect("manifest");
        };
        let index = |root: &Path, index_run_id: &str, event: serde_json::Value| {
            let paths = crate::runner::persist::PersistPaths::from_workdir(root).expect("paths");
            crate::runner::persist::append_run_index_event(&paths, index_run_id, &event, true)
                .expect("append to an event index");
        };
        let now = chrono::Utc::now().timestamp_millis();
        let day = 86_400_000;

        // Ended: 11m 51s, then 2m 00s, then 25m 43s, days apart.
        let (workspace, run_id, _lock) =
            run_of(&["T1", "T2", "T3"], GraphCheckpointStatus::Succeeded);
        let root = workspace.path();
        write_manifest(
            root,
            &run_id,
            vec![
                part(1, &run_id, now - 3 * day, Some(("failed", 711_416))),
                part(2, "serve-2", now - 2 * day, Some(("interrupted", 120_000))),
                part(3, "serve-3", now - day, Some(("succeeded", 1_543_382))),
            ],
        );
        // Each part's own events end with its own run_completed.
        for (index_run_id, ms) in [(run_id.as_str(), 711_416), ("serve-3", 1_543_382)] {
            index(
                root,
                index_run_id,
                serde_json::json!({
                    "type": "run_completed", "duration_ms": ms, "outcome": "succeeded",
                    "run_id": index_run_id, "ts_millis": now,
                }),
            );
        }
        let text = text_of(&status_of(root).await);
        let readings = text.lines().nth(2).expect("the readings line");
        assert_eq!(
            readings, "  3/3 tasks · 39m 34s · $0.15 · 3/3 checks",
            "{text}"
        );

        // Running: the resume has gone 65 s since roko accepted it, and its
        // plan check runs.
        let (workspace, run_id, _lock) =
            run_of(&["T1", "T2", "T3"], GraphCheckpointStatus::Running);
        let root = workspace.path();
        write_manifest(
            root,
            &run_id,
            vec![
                part(1, &run_id, now - day, Some(("failed", 711_416))),
                part(2, "serve-2", now - 65_000, None),
            ],
        );
        index(
            root,
            &run_id,
            serde_json::json!({
                "type": "run_completed", "duration_ms": 711_416, "outcome": "failed",
                "run_id": run_id, "ts_millis": now - day + 711_416,
            }),
        );
        index(
            root,
            "serve-2",
            serde_json::json!({
                "type": "plan_check_started", "plan_id": "demo", "stage": "regression",
                "step": 1, "steps": 1, "name": "grep", "scope": "command",
                "command": "grep -q parser README.md", "source": "authored",
                "run_id": "serve-2", "ts_millis": now - 5_000,
            }),
        );
        let text = text_of(&status_of(root).await);
        let readings = text.lines().nth(2).expect("the readings line");
        // 711.4 s and 65 s: 12m 56s, give or take the second the test takes.
        assert!(readings.starts_with("  3/3 tasks · 12m 5"), "{text}");
        let check = text
            .lines()
            .find(|line| line.contains("plan check"))
            .unwrap_or_else(|| panic!("no plan check row: {text}"));
        assert!(check.contains("grep -q parser README.md"), "{text}");
        assert!(check.ends_with("checking"), "{text}");
    }

    /// bug-80c642: SPENT never falls as a try settles. Replayed in the order
    /// a run commits them: each of T2's model calls (the cost ledger commits
    /// what the try has spent, then the hub hears of the call), the ledger
    /// settling the try's spend as its agent's call ends, its verdict line
    /// once its checks pass, then its cost row and `attempt_settled`. SPENT
    /// counts T2 once at each: it grows with its calls and holds as it
    /// settles.
    #[tokio::test]
    async fn plan_status_spent_never_falls_as_a_try_settles() {
        let (workspace, run_id, _lock, ledger) =
            run_with_ledger(&["T1"], GraphCheckpointStatus::Running);
        let root = workspace.path();
        let run_dir = RokoLayout::for_project(root).run_dir(&run_id);
        let paths = crate::runner::persist::PersistPaths::from_workdir(root).expect("paths");
        let index = |event: serde_json::Value| {
            crate::runner::persist::append_run_index_event(&paths, &run_id, &event, true)
                .expect("append to the run's event index");
        };
        let now = chrono::Utc::now().timestamp_millis();
        let key = AttemptKey::new(run_id.as_str(), "demo", "T2", 1);
        let writer = TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default())
            .expect("spawn writer");
        assert!(writer.submit(AttemptOpenRecord::new(
            AttemptIdentity::new(&key),
            now - 40_000
        )));
        writer.close();
        let hold = |spent_micro_usd| CommittedHold {
            attempt_key: Some(key.attempt_key()),
            spent_micro_usd,
            ..CommittedHold::default()
        };
        let call = |call: u32, so_far: f64| {
            serde_json::json!({
                "type": "call_cost", "plan_id": "demo", "task_id": "T2", "attempt": 1,
                "call": call, "cost_usd": 0.02, "attempt_cost_usd": so_far, "run_id": run_id,
                "ts_millis": now,
            })
        };
        let spent = |text: String| {
            text.lines()
                .nth(2)
                .and_then(|readings| readings.split(" · ").find(|part| part.starts_with('$')))
                .map(str::to_string)
                .unwrap_or_else(|| panic!("no SPENT: {text}"))
        };
        let mut seen = Vec::new();

        // T2's two calls.
        ledger
            .persist(150_000, 20_000, vec![hold(10_000)])
            .expect("cost ledger");
        index(call(1, 0.01));
        seen.push(spent(text_of(&status_of(root).await)));
        ledger
            .persist(150_000, 50_000, vec![hold(30_000)])
            .expect("cost ledger");
        index(call(2, 0.03));
        seen.push(spent(text_of(&status_of(root).await)));
        // Its agent's call ends: the ledger settles what the try spent, while
        // its checks run.
        ledger.persist(180_000, 0, Vec::new()).expect("cost ledger");
        seen.push(spent(text_of(&status_of(root).await)));
        // Its checks pass: its verdict line closes the try.
        let mut verdict =
            AttemptVerdictRecord::settle(AttemptIdentity::new(&key), AttemptOutcome::Passed, true);
        verdict.cost.billed_usd = Some(0.03);
        let writer = TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default())
            .expect("spawn writer");
        assert!(writer.submit(verdict));
        writer.close();
        seen.push(spent(text_of(&status_of(root).await)));
        // The hub hears its cost, then its settlement.
        index(serde_json::json!({
            "type": "efficiency_event", "plan_id": "demo", "task_id": "T2", "attempt": 1,
            "metric": "cost_usd", "value": 0.03, "run_id": run_id, "ts_millis": now,
        }));
        index(serde_json::json!({
            "type": "attempt_settled", "plan_id": "demo", "task_id": "T2", "attempt": 1,
            "settled": { "verdict": "passed", "cost_usd": 0.03 }, "run_id": run_id,
            "ts_millis": now,
        }));
        seen.push(spent(text_of(&status_of(root).await)));

        assert_eq!(seen, ["$0.16", "$0.18", "$0.18", "$0.18", "$0.18"]);
    }

    /// The records roko keeps of writing plan `demo` before it ran: the
    /// planner call's spend, under the pseudo task `generate`, and its
    /// episode, `plan:generate:demo`.
    async fn written_by_roko(root: &Path) {
        let spend = crate::plan_authoring::AuthoringSpend::generation(root, "demo", None);
        spend
            .record(&crate::agent_exec::AgentCapture {
                exit_code: 0,
                output: String::new(),
                usage: roko_core::Usage {
                    input_tokens: 48_000,
                    output_tokens: 4_000,
                    cost_usd: 0.22,
                    ..roko_core::Usage::default()
                },
                priced: true,
                priced_as: None,
                api_equiv_usd: None,
                price_snapshot_id: None,
                model: "gpt-5.4-mini".to_string(),
                provider: "openai".to_string(),
                duration_ms: 90_000,
            })
            .await;
        let (episode, _) = crate::agent_episode::build_capture_episode(
            "claude",
            Some("gpt-5.4-mini"),
            "plan-generate",
            "plan:generate:demo",
            "the request",
            "the plan",
            true,
            chrono::Utc::now() - chrono::Duration::minutes(6),
            90_000,
            None,
        );
        let episodes = RokoLayout::for_project(root).episodes_path();
        let line = serde_json::to_string(&episode).expect("episode JSON");
        std::fs::write(&episodes, format!("{line}\n")).expect("episodes.jsonl");
    }

    /// bug-2e5023: the records of a plan's writing are not tasks. The status
    /// of a plan roko wrote lists its three tasks and nothing else, and the
    /// planner call is not one of the run's calls.
    #[tokio::test]
    async fn plan_status_lists_only_the_plans_tasks() {
        let workspace = demo_run(GraphCheckpointStatus::Interrupted, 1);
        written_by_roko(workspace.path()).await;
        let status = status_of(workspace.path()).await;
        let text = text_of(&status);
        assert!(text.contains(" task 3  Document the parser "), "{text}");
        assert!(!text.contains("task 4"), "{text}");
        assert!(!text.contains("not in tasks.toml"), "{text}");
        let run = status.run.as_ref().expect("the run's report");
        let ids: Vec<&str> = run.tasks.iter().map(|task| task.task_id.as_str()).collect();
        assert_eq!(ids, ["T1", "T2", "T3"]);
        let run_state = run.run_state.as_ref().expect("the run's state");
        assert_eq!(run_state.total_agent_calls, 0, "{run_state:?}");
        assert_eq!(run_state.total_tokens_in, 0, "{run_state:?}");
    }

    /// What a write would change: each file's bytes, and each file's and
    /// directory's inode and modified time.
    type Entry = (Option<Vec<u8>>, u64, std::time::SystemTime);

    /// Every file and directory under `root`, `.git` included. A file
    /// rewritten with the same bytes has a new inode or time; a file created
    /// or removed changes its directory's time.
    fn files_under(root: &Path) -> std::collections::BTreeMap<std::path::PathBuf, Entry> {
        use std::os::unix::fs::MetadataExt;

        let mut entries = std::collections::BTreeMap::new();
        let mut dirs = vec![root.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).expect("read dir") {
                let path = entry.expect("dir entry").path();
                let metadata = std::fs::symlink_metadata(&path).expect("metadata");
                let modified = metadata.modified().expect("modified time");
                let bytes = if metadata.is_dir() {
                    dirs.push(path.clone());
                    None
                } else {
                    Some(std::fs::read(&path).expect("read file"))
                };
                entries.insert(path, (bytes, metadata.ino(), modified));
            }
        }
        entries
    }

    /// bug-62760a: `roko plan status` only reads (bug-399240's rule: a view
    /// never writes). The checkout's index holds stale stat data for
    /// `tasks.toml`, which `git status` would refresh and write back; every
    /// file under the workspace, `.git/index` included, keeps its bytes, its
    /// inode and its time, and no file comes or goes.
    #[tokio::test]
    async fn plan_status_writes_nothing() {
        let workspace = demo_run(GraphCheckpointStatus::Interrupted, 1);
        let root = workspace.path();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(root)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(args)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .env_remove("GIT_OPTIONAL_LOCKS")
                .status()
                .expect("git");
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "the plan"]);
        // The file's time moves and its bytes stay.
        std::fs::File::options()
            .write(true)
            .open(root.join("plans/demo/tasks.toml"))
            .expect("open tasks.toml")
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
            .expect("set its time");
        let before = files_under(root);

        let status = status_of(root).await;
        assert!(text_of(&status).contains("task 3"));

        let after = files_under(root);
        let changed: Vec<String> = after
            .iter()
            .filter(|(path, entry)| before.get(*path) != Some(*entry))
            .map(|(path, _)| path)
            .chain(before.keys().filter(|path| !after.contains_key(*path)))
            .map(|path| {
                path.strip_prefix(root)
                    .unwrap_or(path)
                    .display()
                    .to_string()
            })
            .collect();
        assert!(changed.is_empty(), "plan status wrote {changed:?}");
    }
}
