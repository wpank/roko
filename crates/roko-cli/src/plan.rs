//! `roko plan` subcommand helpers for discovered plan directories.
//!
//! The canonical layout is `plans/<plan-id>/plan.md` with a sibling
//! `tasks.toml`. Legacy flat markdown files under `plans/` or `.roko/plans/`
//! are still discoverable, but new plans should use the directory layout.

use std::fs;
use std::path::{Path, PathBuf};

use crate::orchestrator::plan_discovery::{PlanDir, find_plan_dirs};
use crate::orchestrator::{DiscoveryError, PlanInfo, discover_plans};

/// Resolve the workspace plans directory: `plans/`, unless the workspace keeps
/// its plans in the legacy `.roko/plans/` (see
/// [`roko_fs::workspace_plans::workspace_plans_dir`], which roko-serve uses
/// too). In a new workspace `plans/` does not exist until the first plan is
/// written; the code that writes it creates the directory.
#[must_use]
pub fn plans_dir(workdir: &Path) -> PathBuf {
    roko_fs::workspace_plans::workspace_plans_dir(workdir)
}

/// Return the stable orchestration id for a discovered plan.
#[must_use]
pub fn stable_plan_id(plan_info: &PlanInfo) -> &str {
    plan_info
        .frontmatter
        .as_ref()
        .and_then(|fm| fm.plan.as_deref())
        .filter(|plan_id| !plan_id.trim().is_empty())
        .unwrap_or(&plan_info.base)
}

/// Return the sibling `tasks.toml` path for a directory-style plan.
#[must_use]
pub fn tasks_path(plan_info: &PlanInfo) -> Option<PathBuf> {
    match plan_info.path.file_name().and_then(|name| name.to_str()) {
        Some("plan.md") => plan_info.path.parent().map(|dir| dir.join("tasks.toml")),
        Some("tasks.toml") => Some(plan_info.path.clone()),
        _ => None,
    }
}

/// A plan summary (used in list output).
#[derive(Debug, Clone)]
pub struct PlanSummary {
    /// Plan identifier (derived from the filename).
    pub id: String,
    /// Human-readable title.
    pub title: String,
    /// Number of tasks in the plan.
    pub task_count: usize,
    /// Its tasks' ids, in plan order: what the TASKS reading of its last run
    /// counts over ([`overlay_graph_checkpoint_status`]).
    pub task_ids: Vec<String>,
    /// Number of completed tasks observed for the plan: its last run's tasks
    /// that passed when it has run, else the tasks its `tasks.toml` marks
    /// done.
    pub tasks_done: usize,
    /// Number of failed tasks observed for the plan.
    pub tasks_failed: usize,
    /// Whether the plan has been completed.
    pub completed: bool,
    /// Plan lifecycle status from `[meta].status`, when present.
    pub status: String,
    /// Replacement queue or plan declared by `[meta].superseded_by`.
    pub superseded_by: Option<String>,
    /// Whether `[meta].status` marks the plan a fixture, a demo or test plan.
    /// It stays set once [`overlay_graph_checkpoint_status`] has replaced
    /// `status` with the state of the plan's last run (gap-8f84d1).
    pub fixture: bool,
    /// Whether the plan's `tasks.toml` is missing modern fields.
    pub old_format: bool,
    /// Last error message from executor state, if any.
    pub last_error: Option<String>,
    /// Plan set containing this plan, relative to the plans root and
    /// `/`-separated (e.g. `"portal-programme"`). `None` for top-level plans.
    pub group: Option<String>,
}

impl PlanSummary {
    #[must_use]
    pub fn status_label(&self) -> String {
        match self.status.as_str() {
            "superseded" => "superseded".to_string(),
            "archived" => "archived".to_string(),
            _ if self.completed => "done".to_string(),
            _ if self.tasks_done > 0 || self.tasks_failed > 0 => "in-progress".to_string(),
            _ => "pending".to_string(),
        }
    }
}

impl std::fmt::Display for PlanSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let status_label = if matches!(self.status.as_str(), "superseded" | "archived") {
            let replacement = self
                .superseded_by
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .map(|value| format!(" by {value}"))
                .unwrap_or_default();
            format!("{}{replacement}", self.status)
        } else if self.completed {
            format!("done {}/{}", self.tasks_done, self.task_count)
        } else if self.tasks_done > 0 || self.tasks_failed > 0 {
            let mut parts = Vec::new();
            if self.tasks_done > 0 {
                parts.push(format!("{} done", self.tasks_done));
            }
            if self.tasks_failed > 0 {
                parts.push(format!("{} failed", self.tasks_failed));
            }
            let in_progress = self
                .task_count
                .saturating_sub(self.tasks_done)
                .saturating_sub(self.tasks_failed);
            if in_progress > 0 {
                parts.push(format!("{in_progress} remaining"));
            }
            format!(
                "{}/{} ({})",
                self.tasks_done,
                self.task_count,
                parts.join(", ")
            )
        } else if self.task_count > 0 {
            format!("pending 0/{}", self.task_count)
        } else {
            "pending".to_string()
        };
        let icon = if self.old_format { "⚠ " } else { "" };
        let error_hint = self
            .last_error
            .as_deref()
            .map(|e| format!("  err: {e}"))
            .unwrap_or_default();
        write!(
            f,
            "{icon}{:<16} {:<40} tasks={:<4} [{status_label}]{error_hint}",
            self.id, self.title, self.task_count,
        )
    }
}

/// A plan task entry.
#[derive(Debug, Clone)]
pub struct PlanTask {
    /// Task identifier within the plan.
    pub id: String,
    /// Description of what this task does.
    pub description: String,
    /// IDs of tasks this one depends on.
    pub depends_on: Vec<String>,
    /// Files this task is expected to modify.
    pub files: Vec<String>,
    /// Whether this task has been completed.
    pub completed: bool,
}

/// A full plan document.
#[derive(Debug, Clone)]
pub struct Plan {
    /// Plan identifier.
    pub id: String,
    /// Human-readable title.
    pub title: String,
    /// Detailed description of the plan's goal.
    pub description: String,
    /// Ordered list of tasks.
    pub tasks: Vec<PlanTask>,
}

impl Plan {
    /// Create a new empty plan.
    #[must_use]
    pub const fn new(id: String, title: String, description: String) -> Self {
        Self {
            id,
            title,
            description,
            tasks: Vec::new(),
        }
    }

    /// Add a task to the plan.
    pub fn add_task(&mut self, task: PlanTask) {
        self.tasks.push(task);
    }

    /// Summarize this plan.
    #[must_use]
    pub fn summary(&self) -> PlanSummary {
        let completed = !self.tasks.is_empty() && self.tasks.iter().all(|t| t.completed);
        PlanSummary {
            id: self.id.clone(),
            title: self.title.clone(),
            task_count: self.tasks.len(),
            task_ids: self.tasks.iter().map(|task| task.id.clone()).collect(),
            tasks_done: self.tasks.iter().filter(|task| task.completed).count(),
            tasks_failed: 0,
            completed,
            status: if completed { "done" } else { "ready" }.into(),
            superseded_by: None,
            fixture: false,
            old_format: false,
            last_error: None,
            group: None,
        }
    }

    /// Validate the plan for internal consistency.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if self.id.is_empty() {
            errors.push("plan id must not be empty".into());
        }
        if self.title.is_empty() {
            errors.push("plan title must not be empty".into());
        }

        let task_ids: Vec<&str> = self.tasks.iter().map(|t| t.id.as_str()).collect();
        for task in &self.tasks {
            for dep in &task.depends_on {
                if !task_ids.contains(&dep.as_str()) {
                    errors.push(format!(
                        "task '{}' depends on unknown task '{}'",
                        task.id, dep
                    ));
                }
            }
            // Check for self-dependency.
            if task.depends_on.contains(&task.id) {
                errors.push(format!("task '{}' depends on itself", task.id));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// List plan files in the plans directory (the paths of [`discover_plans`]).
pub fn list_plan_files(workdir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let dir = plans_dir(workdir);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut plans: Vec<PathBuf> = discover_plans(&dir)
        .map_err(std::io::Error::other)?
        .into_iter()
        .map(|plan_info| plan_info.path)
        .collect();
    plans.sort();
    Ok(plans)
}

/// Plan directories under the workspace plans root, keyed by plan id.
///
/// Callers that hold plan state by id (the TUI, checkpoints) use this to find
/// a plan's directory, which may sit inside a plan set rather than directly
/// under `plans/`. Discovery failures (a missing root, duplicate plan ids)
/// yield an empty map after a warning.
#[must_use]
pub fn plan_dirs_by_id(workdir: &Path) -> std::collections::BTreeMap<String, PlanDir> {
    let root = plans_dir(workdir);
    match find_plan_dirs(&root) {
        Ok(plan_dirs) => plan_dirs
            .into_iter()
            .map(|plan_dir| (plan_dir.id.clone(), plan_dir))
            .collect(),
        Err(DiscoveryError::DirMissing(_)) => std::collections::BTreeMap::new(),
        Err(error) => {
            tracing::warn!(root = %root.display(), %error, "plan discovery failed");
            std::collections::BTreeMap::new()
        }
    }
}

/// Whether a task's `tasks.toml` status counts it as complete: `done`,
/// `completed`, `passed` or `skipped`. The plan listing and the plan API both
/// count completed tasks with it.
#[must_use]
pub fn task_status_is_complete(status: &str) -> bool {
    matches!(status, "done" | "completed" | "passed" | "skipped")
}

/// A discovered plan's title, by [`roko_core::task::plan_title`]: its
/// `[meta] title`, else the title of its `plan.md`, else its plan id
/// (bug-ce2967). The plan list, the plan API and run events all name a plan
/// this way.
#[must_use]
pub fn plan_title(plan_info: &PlanInfo) -> String {
    let meta_title = tasks_path(plan_info).and_then(|path| meta_title(&path));
    let is_tasks_file = plan_info
        .path
        .file_name()
        .is_some_and(|name| name == "tasks.toml");
    // A task-only plan has no document; discovery names the plan's `plan.md`
    // (or a legacy `.md` file) when there is one.
    let plan_md = if is_tasks_file {
        None
    } else {
        fs::read_to_string(&plan_info.path).ok()
    };
    roko_core::task::plan_title(
        meta_title.as_deref(),
        plan_md.as_deref(),
        stable_plan_id(plan_info),
    )
}

/// The `[meta] title` of the `tasks.toml` at `path`, when it has one.
fn meta_title(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let table: toml::Table = toml::from_str(&text).ok()?;
    table
        .get("meta")?
        .get("title")?
        .as_str()
        .map(ToOwned::to_owned)
}

/// Build a display summary from a discovered plan entry.
#[must_use]
pub fn summarize_plan_info(plan_info: &PlanInfo) -> PlanSummary {
    let title = plan_title(plan_info);
    let tasks_path = tasks_path(plan_info);
    let mut meta_status = String::new();
    let mut superseded_by = None;
    let mut task_ids = Vec::new();
    let (task_count, tasks_done, tasks_failed, old_format) = match tasks_path.as_deref() {
        Some(path) if path.is_file() => {
            let old_format = matches!(
                crate::task_parser::TasksFile::validate_modern_fields(path),
                Ok(issues) if !issues.is_empty()
            );
            match crate::task_parser::TasksFile::parse(path) {
                Ok(tasks_file) => {
                    meta_status = tasks_file.meta.status.clone();
                    superseded_by = tasks_file.meta.superseded_by.clone();
                    task_ids = tasks_file.tasks.iter().map(|t| t.id.clone()).collect();
                    let total = tasks_file.tasks.len();
                    let done = tasks_file
                        .tasks
                        .iter()
                        .filter(|t| task_status_is_complete(&t.status))
                        .count();
                    let failed = tasks_file
                        .tasks
                        .iter()
                        .filter(|t| {
                            matches!(t.status.as_str(), "failed" | "error" | "gate_rejected")
                        })
                        .count();
                    (total, done, failed, old_format)
                }
                Err(_) => (0, 0, 0, old_format),
            }
        }
        _ => (0, 0, 0, false),
    };

    let completed = task_count > 0 && tasks_done == task_count;
    let fixture = meta_status.trim() == "fixture";
    let status = if meta_status.trim().is_empty() {
        if completed { "done" } else { "ready" }.to_string()
    } else {
        meta_status
    };
    PlanSummary {
        id: stable_plan_id(plan_info).to_string(),
        title,
        task_count,
        task_ids,
        tasks_done,
        tasks_failed,
        completed,
        status,
        superseded_by,
        fixture,
        old_format,
        last_error: None,
        group: plan_info.group.clone(),
    }
}

/// [`discover_plans`] in the workspace plans directory. A workspace without
/// one, such as a new workspace before its first plan, has no plans.
fn discover_workspace_plans(workdir: &Path) -> Result<Vec<PlanInfo>, DiscoveryError> {
    match discover_plans(&plans_dir(workdir)) {
        Err(DiscoveryError::DirMissing(_)) => Ok(Vec::new()),
        discovered => discovered,
    }
}

/// Discover plans from the workspace plans directory and summarize them.
///
/// # Errors
///
/// Returns any discovery error reported by [`discover_plans`] other than a
/// missing plans directory, which yields no plans.
pub fn summarize_discovered_plans(workdir: &Path) -> Result<Vec<PlanSummary>, DiscoveryError> {
    let plans = discover_workspace_plans(workdir)?;
    let mut summaries: Vec<PlanSummary> = plans.iter().map(summarize_plan_info).collect();
    overlay_graph_checkpoint_status(workdir, &mut summaries);
    Ok(summaries)
}

/// Overlay Graph Engine checkpoint status onto plan summaries.
///
/// The Graph engine writes completion state to
/// `.roko/state/graph/<plan-id>/checkpoint.json` rather than updating
/// `tasks.toml`.  This function reads those checkpoints and promotes
/// `completed` / `tasks_done` / `tasks_failed` / `status` when a terminal
/// checkpoint is present. A checkpoint still `running` whose run has
/// stopped, because its process died, reads `interrupted`. A plan that ran
/// counts the tasks its last run passed, its TASKS reading, whether the run
/// ended or stopped part way (bug-693bb3, bug-d7afee).
pub fn overlay_graph_checkpoint_status(workdir: &Path, summaries: &mut [PlanSummary]) {
    if !roko_fs::RokoLayout::for_project(workdir)
        .graph_root()
        .is_dir()
    {
        return;
    }
    for summary in summaries.iter_mut() {
        let manifest_path =
            crate::graph_checkpoint::GraphCheckpointPaths::for_plan(workdir, &summary.id).manifest;
        if !manifest_path.is_file() {
            continue;
        }
        let Ok(bytes) = fs::read(&manifest_path) else {
            continue;
        };
        // Minimal parse: we only need `status` (and optionally node counts).
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        let Some(status_str) = value.get("status").and_then(|v| v.as_str()) else {
            continue;
        };
        // Compute age suffix from checkpoint updated_at_ms.
        let age_suffix = value
            .get("updated_at_ms")
            .and_then(|v| v.as_u64())
            .map(|ms| {
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let age_secs = now_ms.saturating_sub(ms) / 1_000;
                if age_secs < 60 {
                    format!(" ({}s ago)", age_secs)
                } else if age_secs < 3_600 {
                    format!(" ({}m ago)", age_secs / 60)
                } else if age_secs < 86_400 {
                    format!(" ({}h ago)", age_secs / 3_600)
                } else {
                    format!(" ({}d ago)", age_secs / 86_400)
                }
            })
            .unwrap_or_default();
        // The run's TASKS, as every surface counts them (bug-d7afee): the
        // plan's tasks the checkpoint committed a pass for. tasks.toml never
        // records a Graph run's progress (bug-693bb3).
        if let Ok(Some(inspection)) =
            crate::graph_checkpoint::inspect_canonical_checkpoint(workdir, &summary.id)
        {
            let (passed, _) = inspection.tasks_reading(summary.task_ids.iter().map(String::as_str));
            summary.tasks_done = passed;
        }
        match status_str {
            "succeeded" => {
                summary.completed = true;
                summary.status = format!("done{age_suffix}");
            }
            "failed" => {
                summary.status = format!("failed{age_suffix}");
                // Mark at least one failure if tasks.toml showed 0 failed.
                if summary.tasks_failed == 0 && summary.task_count > 0 {
                    summary.tasks_failed = 1;
                }
            }
            // Every task ran, but some ran no verify step: not done.
            "unverified" => {
                summary.status = format!("unverified{age_suffix}");
            }
            // A run whose process died never wrote its end: it stopped, so it
            // reads as interrupted, as its summary does (bug-693bb3).
            "running"
                if crate::graph_checkpoint::running_checkpoint_has_stopped(
                    workdir,
                    value
                        .get("run_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default(),
                ) =>
            {
                summary.status = format!("interrupted{age_suffix}");
            }
            "running" => {
                if summary.status == "ready" || summary.status == "pending" {
                    summary.status = "running".to_string();
                }
            }
            // The run stopped before every task finished: an interrupted run
            // can resume; an operator cancelled this one (bug-0fe64a).
            "interrupted" | "cancelled" => {
                summary.status = format!("{status_str}{age_suffix}");
            }
            _ => {}
        }
    }
}

/// Find a discovered plan by its stable id or base directory name.
///
/// # Errors
///
/// Returns any discovery error reported by [`discover_plans`] other than a
/// missing plans directory, which yields `None`.
pub fn discover_plan_by_id(
    workdir: &Path,
    plan_id: &str,
) -> Result<Option<PlanInfo>, DiscoveryError> {
    let plans = discover_workspace_plans(workdir)?;
    Ok(plans
        .into_iter()
        .find(|plan_info| stable_plan_id(plan_info) == plan_id || plan_info.base == plan_id))
}

/// Format a list of plan summaries for display.
#[must_use]
pub fn format_plan_list(plans: &[PlanSummary]) -> String {
    if plans.is_empty() {
        return "no plans found".to_string();
    }
    let mut lines = vec![format!(
        "{:<16} {:<40} {:<10} {}",
        "ID", "TITLE", "TASKS", "STATUS"
    )];
    for p in plans {
        lines.push(p.to_string());
    }
    lines.join("\n")
}

/// Format a list of plan summaries as JSON.
#[must_use]
pub fn format_plan_list_json(plans: &[PlanSummary]) -> String {
    let entries: Vec<String> = plans
        .iter()
        .map(|p| {
            format!(
                r#"{{"id":"{}","title":"{}","task_count":{},"tasks_done":{},"tasks_failed":{},"completed":{},"status":"{}","superseded_by":"{}","old_format":{}}}"#,
                p.id,
                p.title.replace('"', "\\\""),
                p.task_count,
                p.tasks_done,
                p.tasks_failed,
                p.completed,
                p.status.replace('"', "\\\""),
                p.superseded_by
                    .as_deref()
                    .unwrap_or("")
                    .replace('"', "\\\""),
                p.old_format,
            )
        })
        .collect();
    format!("[{}]", entries.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_plan() -> Plan {
        let mut plan = Plan::new("p1".into(), "Test Plan".into(), "A test plan".into());
        plan.add_task(PlanTask {
            id: "t1".into(),
            description: "First task".into(),
            depends_on: vec![],
            files: vec!["src/main.rs".into()],
            completed: false,
        });
        plan.add_task(PlanTask {
            id: "t2".into(),
            description: "Second task".into(),
            depends_on: vec!["t1".into()],
            files: vec!["src/lib.rs".into()],
            completed: false,
        });
        plan
    }

    #[test]
    fn plan_summary_reflects_tasks() {
        let plan = sample_plan();
        let summary = plan.summary();
        assert_eq!(summary.id, "p1");
        assert_eq!(summary.task_count, 2);
        assert!(!summary.completed);
    }

    #[test]
    fn plan_summary_completed_when_all_tasks_done() {
        let mut plan = sample_plan();
        for task in &mut plan.tasks {
            task.completed = true;
        }
        assert!(plan.summary().completed);
    }

    #[test]
    fn plan_summary_not_completed_with_empty_tasks() {
        let plan = Plan::new("p".into(), "Empty".into(), "".into());
        assert!(!plan.summary().completed);
    }

    #[test]
    fn validate_ok_for_valid_plan() {
        let plan = sample_plan();
        assert!(plan.validate().is_ok());
    }

    #[test]
    fn validate_catches_unknown_dependency() {
        let mut plan = sample_plan();
        plan.tasks[0].depends_on.push("nonexistent".into());
        let errors = plan.validate().unwrap_err();
        assert!(errors.iter().any(|e| e.contains("nonexistent")));
    }

    #[test]
    fn validate_catches_self_dependency() {
        let mut plan = sample_plan();
        plan.tasks[0].depends_on.push("t1".into());
        let errors = plan.validate().unwrap_err();
        assert!(errors.iter().any(|e| e.contains("depends on itself")));
    }

    #[test]
    fn validate_catches_empty_id() {
        let plan = Plan::new(String::new(), "title".into(), "desc".into());
        let errors = plan.validate().unwrap_err();
        assert!(errors.iter().any(|e| e.contains("id must not be empty")));
    }

    #[test]
    fn tasks_path_accepts_task_only_plan_info() {
        let info = PlanInfo {
            base: "P08-example".into(),
            num: "P08".into(),
            path: PathBuf::from("/repo/plans/P08-example/tasks.toml"),
            frontmatter: None,
            group: None,
        };

        assert_eq!(
            tasks_path(&info),
            Some(PathBuf::from("/repo/plans/P08-example/tasks.toml"))
        );
    }

    #[test]
    fn format_plan_list_empty() {
        assert_eq!(format_plan_list(&[]), "no plans found");
    }

    #[test]
    fn format_plan_list_shows_entries() {
        let summaries = vec![PlanSummary {
            id: "p1".into(),
            title: "Test".into(),
            task_count: 3,
            task_ids: Vec::new(),
            tasks_done: 0,
            tasks_failed: 0,
            completed: false,
            status: "ready".into(),
            superseded_by: None,
            fixture: false,
            old_format: false,
            last_error: None,
            group: None,
        }];
        let text = format_plan_list(&summaries);
        assert!(text.contains("p1"));
        assert!(text.contains("Test"));
        assert!(text.contains("pending 0/3"));
    }

    #[test]
    fn format_plan_list_json_structure() {
        let summaries = vec![
            PlanSummary {
                id: "a".into(),
                title: "Alpha".into(),
                task_count: 1,
                task_ids: Vec::new(),
                tasks_done: 0,
                tasks_failed: 0,
                completed: true,
                status: "done".into(),
                superseded_by: None,
                fixture: false,
                old_format: false,
                last_error: None,
                group: None,
            },
            PlanSummary {
                id: "b".into(),
                title: "Beta".into(),
                task_count: 2,
                task_ids: Vec::new(),
                tasks_done: 0,
                tasks_failed: 0,
                completed: false,
                status: "ready".into(),
                superseded_by: None,
                fixture: false,
                old_format: true,
                last_error: None,
                group: None,
            },
        ];
        let json = format_plan_list_json(&summaries);
        assert!(json.starts_with('['));
        assert!(json.ends_with(']'));
        assert!(json.contains(r#""id":"a""#));
        assert!(json.contains(r#""completed":false"#));
        assert!(json.contains(r#""old_format":true"#));
    }

    const MINIMAL_TASKS: &str = "[meta]\nplan = \"p\"\n\n[[task]]\nid = \"t1\"\ntitle = \"Task\"\n";

    fn write_tasks(plan_dir: &Path) {
        std::fs::create_dir_all(plan_dir).unwrap();
        std::fs::write(plan_dir.join("tasks.toml"), MINIMAL_TASKS).unwrap();
    }

    fn listed_ids(workdir: &Path) -> Vec<String> {
        let mut ids: Vec<String> = summarize_discovered_plans(workdir)
            .unwrap()
            .into_iter()
            .map(|summary| summary.id)
            .collect();
        ids.sort();
        ids
    }

    #[test]
    fn uses_legacy_location_when_it_holds_the_plans() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".roko").join("plans");
        write_tasks(&dir.join("old-plan"));

        assert_eq!(plans_dir(tmp.path()), dir);
    }

    #[test]
    fn new_workspace_uses_top_level_location() {
        let dir = plans_dir(Path::new("/project"));
        assert_eq!(dir, PathBuf::from("/project/plans"));

        // `roko init` leaves an empty `.roko/plans/`; it holds no plans.
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".roko").join("plans")).unwrap();
        assert_eq!(plans_dir(tmp.path()), tmp.path().join("plans"));
    }

    #[test]
    fn new_workspace_lists_no_plans_until_the_first_is_written_to_plans() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".roko").join("plans")).unwrap();

        assert!(listed_ids(tmp.path()).is_empty());
        assert!(discover_plan_by_id(tmp.path(), "first").unwrap().is_none());

        write_tasks(&plans_dir(tmp.path()).join("first"));

        assert!(tmp.path().join("plans/first/tasks.toml").is_file());
        assert_eq!(listed_ids(tmp.path()), vec!["first"]);
        assert!(discover_plan_by_id(tmp.path(), "first").unwrap().is_some());
    }

    #[test]
    fn legacy_workspace_lists_its_plans_and_new_plans_join_them() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join(".roko").join("plans");
        write_tasks(&legacy.join("old-plan"));

        assert_eq!(listed_ids(tmp.path()), vec!["old-plan"]);

        write_tasks(&plans_dir(tmp.path()).join("new-plan"));

        assert!(legacy.join("new-plan/tasks.toml").is_file());
        assert!(!tmp.path().join("plans").exists());
        assert_eq!(listed_ids(tmp.path()), vec!["new-plan", "old-plan"]);
    }

    /// `roko_fs::workspace_plans::holds_plans` restates plan discovery's
    /// definition of a plan (roko-fs cannot depend on roko-cli); keep the two
    /// in step.
    #[test]
    fn holds_plans_agrees_with_plan_discovery() {
        let layouts: &[&[&str]] = &[
            &[],
            &["INDEX.md", "README.md", "notes.txt"],
            &["enriched-plan/context.json"],
            &[
                "archive/old/tasks.toml",
                "_meta/x/tasks.toml",
                ".hidden/y/plan.md",
            ],
            &["a/b/c/too-deep/tasks.toml"],
            &["plan-a/tasks.toml"],
            &["plan-b/plan.md"],
            &["programme/01-first/tasks.toml"],
            &["a/b/at-depth-3/tasks.toml"],
            &["02-flat-legacy.md"],
            &["tasks.toml"],
        ];
        for layout in layouts {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("plans-root");
            std::fs::create_dir_all(&root).unwrap();
            for file in *layout {
                let path = root.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, "").unwrap();
            }

            let discovered = !discover_plans(&root).unwrap().is_empty();
            assert_eq!(
                roko_fs::workspace_plans::holds_plans(&root),
                discovered,
                "{layout:?}"
            );
        }
    }

    #[test]
    fn prefers_top_level_location_when_present() {
        let tmp = tempfile::tempdir().unwrap();
        let top_level = tmp.path().join("plans");
        std::fs::create_dir_all(&top_level).unwrap();

        assert_eq!(plans_dir(tmp.path()), top_level);
    }

    #[test]
    fn list_plan_files_empty_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let plans = list_plan_files(tmp.path()).unwrap();
        assert!(plans.is_empty());
    }

    #[test]
    fn list_plan_files_finds_directory_and_legacy_markdown_plans() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".roko").join("plans");
        std::fs::create_dir_all(dir.join("plan1")).unwrap();
        std::fs::create_dir_all(dir.join("plan3")).unwrap();
        std::fs::write(dir.join("plan1").join("plan.md"), "# Plan One\n").unwrap();
        std::fs::write(dir.join("plan2.md"), "# Plan Two\n").unwrap();
        std::fs::write(
            dir.join("plan3").join("tasks.toml"),
            "[meta]\nplan = \"plan3\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("notes.txt"), "").unwrap();

        let plans = list_plan_files(tmp.path()).unwrap();
        assert_eq!(plans.len(), 3);
        assert!(plans.iter().any(|p| p.ends_with("plan1/plan.md")));
        assert!(plans.iter().any(|p| p.ends_with("plan2.md")));
        assert!(plans.iter().any(|p| p.ends_with("plan3/tasks.toml")));
    }

    #[test]
    fn list_plan_files_reads_top_level_dir_when_present() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("plans");
        std::fs::create_dir_all(dir.join("plan1")).unwrap();
        std::fs::write(dir.join("plan1").join("plan.md"), "# Plan One\n").unwrap();

        let plans = list_plan_files(tmp.path()).unwrap();
        assert_eq!(plans.len(), 1);
        assert!(plans[0].ends_with("plan1/plan.md"));
    }

    #[test]
    fn plan_summary_display_done() {
        let summary = PlanSummary {
            id: "p1".into(),
            title: "My Plan".into(),
            task_count: 5,
            task_ids: Vec::new(),
            tasks_done: 5,
            tasks_failed: 0,
            completed: true,
            status: "done".into(),
            superseded_by: None,
            fixture: false,
            old_format: true,
            last_error: None,
            group: None,
        };
        let text = summary.to_string();
        assert!(text.contains("p1"));
        assert!(text.contains("My Plan"));
        assert!(text.contains("done 5/5"));
        assert!(text.contains("⚠"));
    }

    #[test]
    fn plan_summary_display_partial_progress() {
        let summary = PlanSummary {
            id: "p2".into(),
            title: "Partial Plan".into(),
            task_count: 5,
            task_ids: Vec::new(),
            tasks_done: 2,
            tasks_failed: 1,
            completed: false,
            status: "ready".into(),
            superseded_by: None,
            fixture: false,
            old_format: false,
            last_error: None,
            group: None,
        };
        let text = summary.to_string();
        assert!(text.contains("2/5"));
        assert!(text.contains("2 done"));
        assert!(text.contains("1 failed"));
        assert!(text.contains("2 remaining"));
    }

    #[test]
    fn plan_summary_display_pending() {
        let summary = PlanSummary {
            id: "p3".into(),
            title: "Fresh Plan".into(),
            task_count: 3,
            task_ids: Vec::new(),
            tasks_done: 0,
            tasks_failed: 0,
            completed: false,
            status: "ready".into(),
            superseded_by: None,
            fixture: false,
            old_format: false,
            last_error: None,
            group: None,
        };
        let text = summary.to_string();
        assert!(text.contains("pending 0/3"));
    }

    #[test]
    fn plan_summary_display_superseded() {
        let summary = PlanSummary {
            id: "old".into(),
            title: "Old Plan".into(),
            task_count: 3,
            task_ids: Vec::new(),
            tasks_done: 0,
            tasks_failed: 0,
            completed: false,
            status: "superseded".into(),
            superseded_by: Some("new-plan".into()),
            fixture: false,
            old_format: false,
            last_error: None,
            group: None,
        };

        assert_eq!(summary.status_label(), "superseded");
        assert!(summary.to_string().contains("superseded by new-plan"));
    }

    /// bug-0fe64a: `plan list` shows an interrupted or cancelled Graph run
    /// instead of the stale tasks.toml status.
    #[test]
    fn overlay_graph_checkpoint_status_shows_interrupted_and_cancelled_runs() {
        let tmp = tempfile::tempdir().unwrap();
        for (plan_id, status) in [("stopped", "interrupted"), ("dropped", "cancelled")] {
            let dir = tmp.path().join(".roko/state/graph").join(plan_id);
            std::fs::create_dir_all(&dir).unwrap();
            let checkpoint = format!(r#"{{"status":"{status}"}}"#);
            std::fs::write(dir.join("checkpoint.json"), checkpoint).unwrap();
        }
        let ready_plan = |id: &str| PlanSummary {
            id: id.into(),
            title: id.into(),
            task_count: 2,
            task_ids: Vec::new(),
            tasks_done: 0,
            tasks_failed: 0,
            completed: false,
            status: "ready".into(),
            superseded_by: None,
            fixture: false,
            old_format: false,
            last_error: None,
            group: None,
        };
        let mut summaries = vec![ready_plan("stopped"), ready_plan("dropped")];

        overlay_graph_checkpoint_status(tmp.path(), &mut summaries);

        let statuses: Vec<&str> = summaries
            .iter()
            .map(|summary| summary.status.as_str())
            .collect();
        assert_eq!(statuses, ["interrupted", "cancelled"]);
        assert!(summaries.iter().all(|summary| !summary.completed));
    }

    #[test]
    fn summarize_plan_info_uses_heading_and_tasks_count() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("plans").join("01-alpha");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("plan.md"),
            "---\nplan: alpha\n---\n# Alpha Title\n\nBody\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("tasks.toml"),
            "[meta]\nplan = \"alpha\"\nmax_parallel = 1\n\n[[task]]\nid = \"t1\"\ntitle = \"Task\"\nverify = []\n",
        )
        .unwrap();

        let plan_info = discover_plan_by_id(tmp.path(), "alpha")
            .unwrap()
            .expect("plan");
        let summary = summarize_plan_info(&plan_info);

        assert_eq!(summary.id, "alpha");
        assert_eq!(summary.title, "Alpha Title");
        assert_eq!(summary.task_count, 1);
    }

    /// bug-ce2967: the plan list names a plan by its `[meta] title`, else
    /// its `plan.md`'s first `# ` heading, else its id: the rule run events
    /// and the plan API use too.
    #[test]
    fn plan_title_reads_meta_title_then_plan_md_then_slug() {
        let tmp = tempfile::tempdir().unwrap();
        let plan = |id: &str, title: Option<&str>, doc: Option<&str>| {
            let dir = tmp.path().join("plans").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            let title = title
                .map(|title| format!("title = {title:?}\n"))
                .unwrap_or_default();
            let tasks = format!(
                "[meta]\nplan = {id:?}\n{title}\n[[task]]\nid = \"t1\"\ntitle = \"Task\"\n"
            );
            std::fs::write(dir.join("tasks.toml"), tasks).unwrap();
            if let Some(doc) = doc {
                std::fs::write(dir.join("plan.md"), doc).unwrap();
            }
        };
        plan(
            "pocket-synth",
            Some("pocket-synth: oscillator, filter, envelope, render"),
            Some("# pocket-synth\n\nThe plan.\n"),
        );
        plan(
            "from-doc",
            None,
            Some("---\nplan: from-doc\n---\n# Written for people\n"),
        );
        plan("bare", None, None);

        let mut titles: Vec<(String, String)> = summarize_discovered_plans(tmp.path())
            .unwrap()
            .into_iter()
            .map(|summary| (summary.id, summary.title))
            .collect();
        titles.sort();
        let expected = [
            ("bare", "bare"),
            ("from-doc", "Written for people"),
            (
                "pocket-synth",
                "pocket-synth: oscillator, filter, envelope, render",
            ),
        ];
        let expected: Vec<(String, String)> = expected
            .iter()
            .map(|(id, title)| ((*id).to_string(), (*title).to_string()))
            .collect();
        assert_eq!(titles, expected);
        let info = discover_plan_by_id(tmp.path(), "pocket-synth")
            .unwrap()
            .expect("plan");
        assert_eq!(
            plan_title(&info),
            "pocket-synth: oscillator, filter, envelope, render"
        );
    }

    #[test]
    fn nested_plan_sets_are_summarized_with_their_group() {
        let tmp = tempfile::tempdir().unwrap();
        let tasks = "[meta]\nplan = \"p\"\n\n[[task]]\nid = \"t1\"\ntitle = \"Task\"\n";
        for dir in [
            "plans/solo",
            "plans/programme/01-backend",
            "plans/archive/old",
        ] {
            let dir = tmp.path().join(dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("tasks.toml"), tasks).unwrap();
        }

        let summaries = summarize_discovered_plans(tmp.path()).unwrap();
        let found: Vec<(&str, Option<&str>)> = summaries
            .iter()
            .map(|summary| (summary.id.as_str(), summary.group.as_deref()))
            .collect();
        assert_eq!(
            found,
            vec![("01-backend", Some("programme")), ("solo", None)]
        );

        let by_id = plan_dirs_by_id(tmp.path());
        assert_eq!(
            by_id.get("01-backend").map(|plan_dir| plan_dir.dir.clone()),
            Some(tmp.path().join("plans/programme/01-backend"))
        );
        assert!(!by_id.contains_key("old"));
        assert!(
            discover_plan_by_id(tmp.path(), "01-backend")
                .unwrap()
                .is_some()
        );
    }
}
