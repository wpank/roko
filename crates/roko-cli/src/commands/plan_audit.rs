//! `roko plan audit`: reconcile each plan's `tasks.toml` statuses with the
//! Graph runs on record (`.roko/state/graph/`).
//!
//! Graph runs record a task's outcome in its plan's checkpoint and leave
//! `tasks.toml` as it was written (gap-082a14), so a plan can read `ready`
//! after a run passed it, or `done` with no run behind it. The audit walks
//! every `tasks.toml` in the plans directory, plan sets included, and reports
//! each such mismatch with a stable code (CI and scripts match on them). It
//! changes no file, and exits 1 when any finding is an error.

use anyhow::{Context as _, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use roko_cli::graph_checkpoint::{
    CheckpointInspection, GraphCheckpointStatus, canonical_checkpoint_plans,
    canonical_task_outcomes, inspect_canonical_checkpoint,
};
use roko_cli::orchestrator::plan_discovery::{DiscoveryError, find_plan_dirs};
use roko_cli::task_parser::TasksFile;
use roko_graph::cells::task_executor::TaskGateVerdict;

/// What an audit finding reports. The codes are stable: CI and scripts match
/// on them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuditCode {
    /// A Graph run succeeded, or recorded a passing verdict for the task, but
    /// tasks.toml still says ready or pending.
    RunSucceededTomlReady,
    /// tasks.toml says done, but no Graph run records the task.
    TaskDoneNotRecorded,
    /// The plan's tasks.toml does not parse, or has no `[meta] plan`.
    PlanSkipped,
    /// The plan's Graph checkpoint exists but cannot be read.
    CheckpointUnreadable,
    /// A Graph checkpoint whose plan is not in the plans directory.
    OrphanCheckpoint,
    /// The last Graph run failed the task and tasks.toml still says ready.
    /// The task may be retried, so this only informs.
    RunFailedTomlReady,
}

impl AuditCode {
    const fn as_str(self) -> &'static str {
        match self {
            Self::RunSucceededTomlReady => "AUDIT_RUN_SUCCEEDED_TOML_READY",
            Self::TaskDoneNotRecorded => "AUDIT_TASK_DONE_NOT_RECORDED",
            Self::PlanSkipped => "AUDIT_PLAN_SKIPPED",
            Self::CheckpointUnreadable => "AUDIT_CHECKPOINT_UNREADABLE",
            Self::OrphanCheckpoint => "AUDIT_ORPHAN_CHECKPOINT",
            Self::RunFailedTomlReady => "AUDIT_RUN_FAILED_TOML_READY",
        }
    }

    /// `error` fails the audit; `warning` and `info` do not.
    const fn severity(self) -> &'static str {
        match self {
            Self::RunSucceededTomlReady | Self::PlanSkipped | Self::CheckpointUnreadable => "error",
            Self::TaskDoneNotRecorded => "warning",
            Self::OrphanCheckpoint | Self::RunFailedTomlReady => "info",
        }
    }
}

/// One reconciliation finding.
#[derive(Debug, Clone, serde::Serialize)]
struct AuditFinding {
    /// Stable code, such as `AUDIT_RUN_SUCCEEDED_TOML_READY`.
    code: &'static str,
    /// `error`, `warning` or `info`.
    severity: &'static str,
    plan_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_id: Option<String>,
    /// The plan's tasks.toml, or the checkpoint, relative to the workspace.
    path: String,
    /// The Graph run the evidence comes from.
    #[serde(skip_serializing_if = "Option::is_none")]
    run_id: Option<String>,
    evidence: String,
}

impl AuditFinding {
    fn new(
        code: AuditCode,
        plan_id: &str,
        task_id: Option<&str>,
        path: &str,
        run_id: Option<&str>,
        evidence: String,
    ) -> Self {
        Self {
            code: code.as_str(),
            severity: code.severity(),
            plan_id: plan_id.to_string(),
            task_id: task_id.map(str::to_string),
            path: path.to_string(),
            run_id: run_id.map(str::to_string),
            evidence,
        }
    }
}

/// Full audit report.
#[derive(Debug, Clone, serde::Serialize)]
struct AuditReport {
    /// Plans with a tasks.toml in the plans directory, plan sets included.
    plans_on_disk: usize,
    /// Of those, the plans with a Graph checkpoint.
    plans_with_graph_runs: usize,
    findings: Vec<AuditFinding>,
}

impl AuditReport {
    fn count(&self, severity: &str) -> usize {
        self.findings
            .iter()
            .filter(|finding| finding.severity == severity)
            .count()
    }

    fn has_errors(&self) -> bool {
        self.count("error") > 0
    }
}

/// A status a task or plan carries before it has run.
fn is_unstarted_status(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "" | "ready" | "pending" | "todo"
    )
}

/// A status that claims a task or plan is finished.
fn is_done_status(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "done" | "complete" | "completed"
    )
}

/// `path` relative to `workdir`, for findings.
fn display_path(workdir: &Path, path: &Path) -> String {
    path.strip_prefix(workdir)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// Whether `verdict` shows a task's work done: a pass, a pass with
/// pre-existing failures, or work already there.
fn is_passing(verdict: TaskGateVerdict) -> bool {
    matches!(
        verdict,
        TaskGateVerdict::Passed
            | TaskGateVerdict::PassedWithPreexistingFailures
            | TaskGateVerdict::AlreadySatisfied
    )
}

/// The tasks whose latest record in `run` carries a passing gate verdict. A
/// task's node is the task id, or `task.<id>.executor` in the rich topology.
fn passed_tasks(
    run: &CheckpointInspection,
    tasks_file: &TasksFile,
) -> BTreeMap<String, TaskGateVerdict> {
    let recorded = &run.recorded;
    let mut passed = BTreeMap::new();
    for task in &tasks_file.tasks {
        let rich_node = format!("task.{}.executor", task.id);
        let verdict = recorded
            .get(&task.id)
            .or_else(|| recorded.get(&rich_node))
            .copied()
            .flatten();
        if let Some(verdict) = verdict
            && is_passing(verdict)
        {
            passed.insert(task.id.clone(), verdict);
        }
    }
    passed
}

/// Compare one plan's tasks.toml statuses with its last Graph run, if any.
fn audit_plan(
    workdir: &Path,
    plan_id: &str,
    path: &str,
    tasks_file: &TasksFile,
    run: Option<&CheckpointInspection>,
    findings: &mut Vec<AuditFinding>,
) {
    let status = run.map(|run| run.manifest.status);
    let run_id = run.map(|run| run.manifest.run_id.as_str());
    let run_label = run_id.unwrap_or_default();
    // An interrupted or cancelled run never counts as done.
    let succeeded = status == Some(GraphCheckpointStatus::Succeeded);
    let passed = run.map_or_else(BTreeMap::new, |run| passed_tasks(run, tasks_file));
    let failed = if status == Some(GraphCheckpointStatus::Failed) {
        canonical_task_outcomes(workdir, plan_id)
            .map(|outcomes| outcomes.failed)
            .unwrap_or_default()
    } else {
        BTreeSet::new()
    };

    let meta_status = tasks_file.meta.status.as_str();
    if succeeded && is_unstarted_status(meta_status) {
        findings.push(AuditFinding::new(
            AuditCode::RunSucceededTomlReady,
            plan_id,
            None,
            path,
            run_id,
            format!("Graph run {run_label} succeeded, but `[meta] status` is `{meta_status}`"),
        ));
    }

    for task in &tasks_file.tasks {
        let task_status = task.status.as_str();
        let verdict = passed.get(&task.id);
        if is_unstarted_status(task_status) && (succeeded || verdict.is_some()) {
            let evidence = match verdict {
                Some(verdict) if !succeeded => format!(
                    "Graph run {run_label} recorded a `{}` verdict for the task, but its status is \
                     `{task_status}`",
                    verdict.as_str()
                ),
                _ => format!(
                    "Graph run {run_label} succeeded, but the task's status is `{task_status}`"
                ),
            };
            findings.push(AuditFinding::new(
                AuditCode::RunSucceededTomlReady,
                plan_id,
                Some(task.id.as_str()),
                path,
                run_id,
                evidence,
            ));
        } else if is_done_status(task_status) && !succeeded && verdict.is_none() {
            let evidence = match status {
                Some(status) => format!(
                    "tasks.toml says `{task_status}`, but Graph run {run_label} ({}) records no \
                     passing verdict for the task",
                    status.as_str()
                ),
                None => format!(
                    "tasks.toml says `{task_status}`, but no Graph run of the plan is recorded"
                ),
            };
            findings.push(AuditFinding::new(
                AuditCode::TaskDoneNotRecorded,
                plan_id,
                Some(task.id.as_str()),
                path,
                run_id,
                evidence,
            ));
        } else if is_unstarted_status(task_status) && failed.contains(&task.id) {
            findings.push(AuditFinding::new(
                AuditCode::RunFailedTomlReady,
                plan_id,
                Some(task.id.as_str()),
                path,
                run_id,
                format!(
                    "Graph run {run_label} failed the task; its status is still `{task_status}`"
                ),
            ));
        }
    }
}

/// Build the full reconciliation report: every plan in the workspace plans
/// directory, plan sets included, against its Graph checkpoint.
fn build_audit_report(workdir: &Path) -> Result<AuditReport> {
    let plans_root = roko_cli::plan::plans_dir(workdir);
    let plan_dirs = match find_plan_dirs(&plans_root) {
        Ok(plan_dirs) => plan_dirs,
        Err(DiscoveryError::DirMissing(_)) => Vec::new(),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("discover plans in {}", plans_root.display()));
        }
    };

    let mut findings = Vec::new();
    let mut plans_on_disk = 0;
    let mut plans_with_graph_runs = 0;
    for plan_dir in plan_dirs.iter().filter(|plan_dir| plan_dir.has_tasks()) {
        plans_on_disk += 1;
        let tasks_path = plan_dir.dir.join("tasks.toml");
        let path = display_path(workdir, &tasks_path);
        let skipped = |evidence: String| {
            AuditFinding::new(
                AuditCode::PlanSkipped,
                &plan_dir.id,
                None,
                &path,
                None,
                evidence,
            )
        };
        let tasks_file = match TasksFile::parse(&tasks_path) {
            Ok(tasks_file) => tasks_file,
            Err(error) => {
                findings.push(skipped(format!("tasks.toml does not parse: {error:#}")));
                continue;
            }
        };
        if tasks_file.meta.plan.trim().is_empty() {
            findings.push(skipped("tasks.toml has no `plan` in `[meta]`".to_string()));
            continue;
        }

        let run = match inspect_canonical_checkpoint(workdir, &plan_dir.id) {
            Ok(run) => run,
            Err(error) => {
                findings.push(AuditFinding::new(
                    AuditCode::CheckpointUnreadable,
                    &plan_dir.id,
                    None,
                    &path,
                    None,
                    format!("{error:#}"),
                ));
                continue;
            }
        };
        if run.is_some() {
            plans_with_graph_runs += 1;
        }
        // Superseded, archived and fixture plans are not run again.
        if matches!(
            tasks_file.meta.status.as_str(),
            "superseded" | "archived" | "fixture"
        ) {
            continue;
        }
        audit_plan(
            workdir,
            &plan_dir.id,
            &path,
            &tasks_file,
            run.as_ref(),
            &mut findings,
        );
    }

    let disk_ids: BTreeSet<&str> = plan_dirs
        .iter()
        .map(|plan_dir| plan_dir.id.as_str())
        .collect();
    for (plan_id, manifest) in canonical_checkpoint_plans(workdir) {
        if !disk_ids.contains(plan_id.as_str()) {
            findings.push(AuditFinding::new(
                AuditCode::OrphanCheckpoint,
                &plan_id,
                None,
                &display_path(workdir, &manifest),
                None,
                format!("a Graph checkpoint, but no plan `{plan_id}` in the plans directory"),
            ));
        }
    }

    findings
        .sort_by(|a, b| (a.code, &a.plan_id, &a.task_id).cmp(&(b.code, &b.plan_id, &b.task_id)));
    Ok(AuditReport {
        plans_on_disk,
        plans_with_graph_runs,
        findings,
    })
}

/// How many findings of a warning or info code the text report lists; JSON
/// lists them all.
const AUDIT_TEXT_LIMIT: usize = 10;

/// Print the audit report in human-readable text format.
fn print_audit_report(report: &AuditReport) {
    println!("Backlog/Plan State Reconciliation Audit");
    println!("{}", "=".repeat(50));
    println!();
    println!(
        "Plans on disk: {}    With a Graph run: {}",
        report.plans_on_disk, report.plans_with_graph_runs
    );
    println!();

    if report.findings.is_empty() {
        println!("No drift: tasks.toml statuses agree with the Graph runs on record.");
        return;
    }

    // Findings are sorted by code: print them a code at a time.
    let mut rest = report.findings.as_slice();
    while let Some(first) = rest.first() {
        let count = rest
            .iter()
            .take_while(|finding| finding.code == first.code)
            .count();
        let (group, tail) = rest.split_at(count);
        rest = tail;
        let (code, severity) = (first.code, first.severity);
        println!("{code} ({severity}, {count}):");
        let shown = if severity == "error" {
            count
        } else {
            AUDIT_TEXT_LIMIT
        };
        for finding in group.iter().take(shown) {
            let target = match &finding.task_id {
                Some(task_id) => format!("{}:{task_id}", finding.plan_id),
                None => finding.plan_id.clone(),
            };
            println!("  [{target}] {} ({})", finding.evidence, finding.path);
        }
        if count > shown {
            let more = count - shown;
            println!("  ... and {more} more (--json lists them all)");
        }
        println!();
    }

    let errors = report.count("error");
    let warnings = report.count("warning");
    let infos = report.count("info");
    println!("Findings: {errors} error(s), {warnings} warning(s), {infos} info");
}

/// `roko plan audit`. Exits 1 when any finding is an error, so CI can run it.
pub(crate) fn cmd_plan_audit(workdir: &Path, json: bool) -> Result<i32> {
    let plans_dir = roko_cli::plan::plans_dir(workdir);
    if !plans_dir.is_dir() {
        println!("No plans directory found at {}", plans_dir.display());
        return Ok(0);
    }

    let report = build_audit_report(workdir)?;

    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_audit_report(&report);
    }

    Ok(i32::from(report.has_errors()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Write `plans/<rel_dir>/tasks.toml`.
    fn write_plan(workdir: &Path, rel_dir: &str, tasks_toml: &str) {
        let dir = workdir.join("plans").join(rel_dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tasks.toml"), tasks_toml).unwrap();
    }

    /// Write the canonical Graph checkpoint of `plan_id`, run `run-1`, and
    /// return its directory.
    fn write_checkpoint(workdir: &Path, plan_id: &str, status: &str) -> PathBuf {
        let dir = workdir.join(".roko/state/graph").join(plan_id);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = serde_json::json!({
            "schema_version": 3,
            "plan_id": plan_id,
            "graph_fingerprint": "fingerprint",
            "run_id": "run-1",
            "activity_log": "activities.jsonl",
            "status": status,
            "updated_at_ms": 0,
        });
        std::fs::write(dir.join("checkpoint.json"), manifest.to_string()).unwrap();
        dir
    }

    /// Record, in run `run-1`, an output of `node_id` stamped `verdict`.
    fn record_verdict(checkpoint_dir: &Path, node_id: &str, verdict: TaskGateVerdict) {
        let mut signals = vec![
            roko_core::Signal::builder(roko_core::Kind::AgentOutput)
                .body(roko_core::Body::text("done"))
                .build(),
        ];
        verdict.stamp(&mut signals);
        // A run's records name its plan as their graph.
        let plan_id = checkpoint_dir.file_name().and_then(|name| name.to_str());
        let record = serde_json::json!({
            "graph_id": plan_id,
            "run_id": "run-1",
            "node_id": node_id,
            "tick": 0,
            "signals": signals,
        });
        let log = checkpoint_dir.join("activities.jsonl");
        std::fs::write(log, format!("{record}\n")).unwrap();
    }

    fn codes(report: &AuditReport) -> Vec<(&str, Option<&str>)> {
        report
            .findings
            .iter()
            .map(|finding| (finding.code, finding.task_id.as_deref()))
            .collect()
    }

    const READY_PLAN: &str = "[meta]\nplan = \"01-x\"\nstatus = \"ready\"\n\n\
        [[task]]\nid = \"T1\"\ntitle = \"First\"\nstatus = \"ready\"\n\n\
        [[task]]\nid = \"T2\"\ntitle = \"Second\"\nstatus = \"ready\"\n";

    #[test]
    fn audit_empty_workspace_reports_no_findings() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("plans")).unwrap();

        let report = build_audit_report(tmp.path()).unwrap();
        assert_eq!(report.plans_on_disk, 0);
        assert_eq!(report.plans_with_graph_runs, 0);
        assert!(report.findings.is_empty());
        assert!(!report.has_errors());
    }

    /// gap-759041: a plan in a plan set whose Graph run succeeded, while its
    /// tasks.toml still says `ready`, is an error.
    #[test]
    fn audit_reports_graph_completed_plan_left_ready() {
        let tmp = tempfile::tempdir().unwrap();
        write_plan(tmp.path(), "set/01-x", READY_PLAN);
        write_checkpoint(tmp.path(), "01-x", "succeeded");

        let report = build_audit_report(tmp.path()).unwrap();
        assert_eq!(report.plans_on_disk, 1);
        assert_eq!(report.plans_with_graph_runs, 1);
        let ready = "AUDIT_RUN_SUCCEEDED_TOML_READY";
        assert_eq!(
            codes(&report),
            [(ready, None), (ready, Some("T1")), (ready, Some("T2"))]
        );
        let finding = &report.findings[1];
        assert_eq!(finding.plan_id, "01-x");
        assert_eq!(finding.path, "plans/set/01-x/tasks.toml");
        assert_eq!(finding.run_id.as_deref(), Some("run-1"));
        assert!(report.has_errors());
    }

    /// An interrupted run never makes its plan done; only a task whose
    /// output carries a passing verdict counts.
    #[test]
    fn audit_counts_only_passed_tasks_of_an_interrupted_run() {
        let tmp = tempfile::tempdir().unwrap();
        write_plan(tmp.path(), "01-x", READY_PLAN);
        let checkpoint_dir = write_checkpoint(tmp.path(), "01-x", "interrupted");
        record_verdict(&checkpoint_dir, "T1", TaskGateVerdict::Passed);

        let report = build_audit_report(tmp.path()).unwrap();
        assert_eq!(
            codes(&report),
            [("AUDIT_RUN_SUCCEEDED_TOML_READY", Some("T1"))]
        );
        assert!(report.findings[0].evidence.contains("`passed` verdict"));
    }

    #[test]
    fn audit_reports_done_task_without_a_run_as_a_warning() {
        let tmp = tempfile::tempdir().unwrap();
        write_plan(
            tmp.path(),
            "01-x",
            "[meta]\nplan = \"01-x\"\n\n\
             [[task]]\nid = \"T1\"\ntitle = \"First\"\nstatus = \"done\"\n",
        );

        let report = build_audit_report(tmp.path()).unwrap();
        assert_eq!(
            codes(&report),
            [("AUDIT_TASK_DONE_NOT_RECORDED", Some("T1"))]
        );
        assert!(!report.has_errors());
    }

    #[test]
    fn audit_reports_unparseable_and_planless_tasks_toml() {
        let tmp = tempfile::tempdir().unwrap();
        write_plan(tmp.path(), "broken", "[meta\nplan = ");
        write_plan(
            tmp.path(),
            "no-plan",
            "[meta]\n\n[[task]]\nid = \"T1\"\ntitle = \"x\"\n",
        );

        let report = build_audit_report(tmp.path()).unwrap();
        let plans: Vec<(&str, &str)> = report
            .findings
            .iter()
            .map(|finding| (finding.code, finding.plan_id.as_str()))
            .collect();
        assert_eq!(
            plans,
            [
                ("AUDIT_PLAN_SKIPPED", "broken"),
                ("AUDIT_PLAN_SKIPPED", "no-plan"),
            ]
        );
        assert!(report.has_errors());
    }

    #[test]
    fn audit_reports_orphan_checkpoint_as_info() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("plans")).unwrap();
        write_checkpoint(tmp.path(), "gone", "succeeded");

        let report = build_audit_report(tmp.path()).unwrap();
        assert_eq!(codes(&report), [("AUDIT_ORPHAN_CHECKPOINT", None)]);
        assert_eq!(report.findings[0].plan_id, "gone");
        assert!(!report.has_errors());
    }

    #[test]
    fn audit_json_lists_findings() {
        let tmp = tempfile::tempdir().unwrap();
        write_plan(tmp.path(), "01-x", READY_PLAN);
        write_checkpoint(tmp.path(), "01-x", "succeeded");

        let report = build_audit_report(tmp.path()).unwrap();
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["plans_on_disk"], 1);
        assert_eq!(json["plans_with_graph_runs"], 1);
        let finding = &json["findings"][0];
        assert_eq!(finding["code"], "AUDIT_RUN_SUCCEEDED_TOML_READY");
        assert_eq!(finding["severity"], "error");
        assert_eq!(finding["run_id"], "run-1");
        assert!(finding.get("task_id").is_none(), "{finding}");
    }
}
