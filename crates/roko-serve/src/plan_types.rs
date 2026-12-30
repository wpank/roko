//! Local plan data types for the HTTP routes.
//!
//! These are pure data structs mirroring `roko_cli::plan::{Plan, PlanTask}`
//! so that `roko-serve` can work with plans without depending on `roko-cli`.

use serde::{Deserialize, Serialize};

/// Wire-format summary of a plan, returned by the plan-list HTTP route.
///
/// Field names mirror `roko_cli::plan::PlanSummary` exactly so that callers
/// can deserialise either source with the same schema.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanSummaryDto {
    /// Stable plan identifier.
    pub id: String,
    /// Human-readable plan title.
    pub title: String,
    /// Total number of tasks in the plan.
    pub task_count: usize,
    /// Number of completed tasks.
    pub tasks_done: usize,
    /// Number of failed tasks.
    pub tasks_failed: usize,
    /// Whether all tasks have been completed.
    pub completed: bool,
    /// Lifecycle status string (e.g. `"done"`, `"ready"`, `"superseded"`).
    pub status: String,
    /// Replacement plan declared by `[meta].superseded_by`, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    /// Whether the plan is a fixture, a demo or test plan: its
    /// `[meta].status` is `"fixture"`. `status` stops saying so once the plan
    /// has run, because the run's state replaces it; this does not change
    /// (gap-8f84d1).
    #[serde(default)]
    pub fixture: bool,
    /// Whether the plan's `tasks.toml` is missing modern fields.
    pub old_format: bool,
    /// Last error message from executor state, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Plan set containing this plan, relative to the plans root and
    /// `/`-separated (e.g. `"portal-programme"`); absent for top-level plans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Estimated wall-clock minutes for the whole plan; absent when not
    /// specified by `[meta].estimated_total_minutes` or per-task estimates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_minutes: Option<u32>,
}

/// Wire-format representation of a single verification step within a task.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PlanTaskVerifyDto {
    /// Phase name (e.g. `"structural"`, `"compile"`, `"test"`).
    pub phase: String,
    /// Shell command to run; exit 0 = pass.
    pub command: String,
    /// Message to display on failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_msg: Option<String>,
    /// Timeout in milliseconds; absent when the step uses the default timeout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

/// Wire-format representation of a single plan task.
///
/// Field names mirror the subset of `roko_cli::task_parser::TaskDef` that the
/// HTTP portal needs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanTaskDto {
    /// Stable task identifier within the plan.
    pub id: String,
    /// Short human-readable task title.
    pub title: String,
    /// Optional longer task description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Agent role assigned to the task, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Complexity tier (e.g. `"mechanical"`, `"focused"`, `"integrative"`).
    pub tier: String,
    /// Current execution status string.
    pub status: String,
    /// IDs of tasks that must complete before this task can start.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Files or paths expected to be touched by the task.
    #[serde(default)]
    pub files: Vec<String>,
    /// Whether the task has been completed.
    pub completed: bool,
    /// Ordered verification phase names (e.g. `["cargo check", "cargo test"]`).
    /// Kept for backward compatibility with older readers; prefer `verify`.
    #[serde(default)]
    pub verify_phases: Vec<String>,
    /// Suggested model for this task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_hint: Option<String>,
    /// Estimated wall-clock minutes for this task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_minutes: Option<u32>,
    /// Ordered verification steps with full detail (phase, command, fail_msg, timeout_ms).
    #[serde(default)]
    pub verify: Vec<PlanTaskVerifyDto>,
}

/// Wire-format envelope returned by the plan-tasks HTTP route, which sends it
/// as it serializes: a field added here reaches every reader (bug-35c1f3).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanTasksDto {
    /// Identifier of the plan these tasks belong to.
    pub plan_id: String,
    /// Total number of tasks in the plan.
    pub task_count: usize,
    /// Ordered list of task details.
    pub tasks: Vec<PlanTaskDto>,
    /// Human-readable plan title, the one the plan listing gives: the first
    /// heading of `plan.md`, else the plan id. Null when the runtime gives
    /// none.
    #[serde(default)]
    pub title: Option<String>,
    /// Maximum number of tasks that can run in parallel for this plan.
    #[serde(default)]
    pub max_parallel: u32,
    /// The plan's own checks (`[meta] verify`), run on its integrated work
    /// once every task has passed (gap-c1726f). A surface counts them with
    /// the tasks' checks from the start.
    #[serde(default)]
    pub plan_checks: Vec<PlanTaskVerifyDto>,
    /// Whether the plan's tasks run the workspace's required rungs after
    /// their own steps (`[meta] workspace_rungs`, unset runs them).
    #[serde(default = "workspace_rungs_default")]
    pub workspace_rungs: bool,
    /// The workspace rungs each task runs after its own steps, by name: the
    /// required `[[gates.rungs]]` that run a command, empty when the plan
    /// opts out. With the tasks' steps and `plan_checks` it makes the CHECKS
    /// total, so a surface needs no config read to count it (PORT-08). The
    /// route fills it from the workspace's config; a runtime leaves it empty.
    #[serde(default)]
    pub workspace_rung_names: Vec<String>,
}

/// A plan runs the workspace's rungs unless it opts out.
fn workspace_rungs_default() -> bool {
    true
}

/// A plan as `GET /api/plans` lists it, and as `GET /api/plans/{id}` starts
/// its answer: the summary's fields, flattened, with `completed_task_count`.
#[derive(Debug, Clone, Serialize)]
pub struct PlanSummaryRow {
    /// The plan's summary.
    #[serde(flatten)]
    pub summary: PlanSummaryDto,
    /// `tasks_done` again, the name older clients read it by.
    pub completed_task_count: usize,
    /// For a plan still being written (`GET /api/plans?writing=true`,
    /// gap-6774b5): its write's `run_id`, `stage`, `elapsed_secs`, `calls`,
    /// `cost_usd` and `max_usd`. Absent for a plan on disk.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub writing: Option<serde_json::Value>,
}

impl From<PlanSummaryDto> for PlanSummaryRow {
    fn from(summary: PlanSummaryDto) -> Self {
        Self {
            completed_task_count: summary.tasks_done,
            summary,
            writing: None,
        }
    }
}

/// `GET /api/plans/{id}`: the plan's row, the run a resume would continue,
/// and its last run whatever became of it.
#[derive(Debug, Clone, Serialize)]
pub struct PlanDetailDto {
    /// The plan's summary and `completed_task_count`.
    #[serde(flatten)]
    pub row: PlanSummaryRow,
    /// The run a resume would continue (bug-cbdb6b, gap-b78706), or null.
    pub resumable_run: Option<crate::runtime::CheckpointRun>,
    /// The plan's last run, from its checkpoint (gap-6d2dd2), or null.
    pub last_run: Option<LastRunDto>,
    /// What a run of the plan may spend when its request sets no cap: the
    /// workspace's `[budget] max_plan_usd`, or null when it sets none. With
    /// `last_run.max_usd` it is the cap a host measures SPENT against
    /// (PORTAL-14).
    pub plan_cap_usd: Option<f64>,
}

/// A plan's last run: what its checkpoint records, and what only the run's
/// request and serve's handle of it know, while serve holds the run.
#[derive(Debug, Clone, Serialize)]
pub struct LastRunDto {
    /// What the checkpoint records.
    #[serde(flatten)]
    pub run: crate::runtime::CheckpointRun,
    /// The cap the run's request set (gap-acfe4b); a resume's cap counts the
    /// whole run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_usd: Option<f64>,
    /// When serve accepted the run, RFC 3339 with milliseconds (gap-c1726f).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    /// On a resumed run, the run time of its parts before the one
    /// `started_at` names, in milliseconds, as the run's manifest records
    /// them (gap-2cd0ec): the run's TIME adds it, as SPENT adds what they
    /// spent. While serve holds no run of the plan, the parts before the
    /// run's latest. Absent when nothing was carried, when serve's run of
    /// the plan is not one of the run's recorded parts (it has not reached
    /// its plan yet), and when a part recorded no run time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub carried_ms: Option<u64>,
}

/// Wire-format representation of a plan's raw TOML source.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanSourceDto {
    /// Stable plan identifier.
    pub id: String,
    /// Workspace-relative path to the `tasks.toml` file.
    pub path: String,
    /// Raw TOML source text, byte-identical to the file on disk.
    pub toml: String,
}

/// A single diagnostic produced by plan validation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanDiagnosticDto {
    /// `"error"` for a finding that keeps the plan from running, which
    /// refuses a save and a run; `"warning"` for any other, which is shown
    /// and refuses nothing, among them an error of a rule that does not
    /// block a run (`PLAN_CONCURRENT_OVERLAP`), which `roko plan validate`
    /// lists as an error.
    pub severity: String,
    /// Short rule code, e.g. `"PLAN_001"`, `"PLAN_005"`.
    pub rule_id: String,
    /// Task that produced the issue, when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// Human-readable description.
    pub message: String,
}

/// Result of validating or saving a plan source.
///
/// Serialized as-is by `POST /api/plans/{id}/validate` and in the
/// `PUT /api/plans/{id}/source` bodies, so its shape is the portal contract's
/// (ask P-3): `errors` and `warnings` are arrays, not counts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanValidationDto {
    /// `true` when there are no error-level diagnostics: nothing keeps the
    /// plan from running, so a save writes it and a run may start.
    pub valid: bool,
    /// One `"<rule_id>: <message>"` line per error-severity diagnostic.
    pub errors: Vec<String>,
    /// One `"<rule_id>: <message>"` line per warning-severity diagnostic.
    pub warnings: Vec<String>,
    /// All diagnostics, errors first.
    #[serde(default)]
    pub diagnostics: Vec<PlanDiagnosticDto>,
}

impl PlanValidationDto {
    /// Build a report from its diagnostics: `valid` when none is an error, and
    /// the `errors` and `warnings` lines derived from them.
    #[must_use]
    pub fn from_diagnostics(diagnostics: Vec<PlanDiagnosticDto>) -> Self {
        let lines = |severity: &str| -> Vec<String> {
            diagnostics
                .iter()
                .filter(|d| d.severity == severity)
                .map(|d| format!("{}: {}", d.rule_id, d.message))
                .collect()
        };
        let errors = lines("error");
        let warnings = lines("warning");
        Self {
            valid: errors.is_empty(),
            errors,
            warnings,
            diagnostics,
        }
    }
}

/// Result of a plan revision request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevisionDto {
    /// Whether the plan source was actually modified (written to disk).
    pub revised: bool,
    /// Number of tasks in the (potentially revised) plan.
    pub task_count: usize,
    /// Validation report for the revised source.
    pub validation: PlanValidationDto,
    /// What the revision changed, task by task (3216); absent when nothing
    /// was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<PlanDiffDto>,
}

/// What a revision changed in a plan, task by task, mirroring
/// `roko_cli::plan_authoring::PlanDiff`: a structural diff of the parsed
/// tables, matched by task id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanDiffDto {
    /// `[meta]` keys whose value changed.
    #[serde(default)]
    pub meta: Vec<KeyChangeDto>,
    /// Ids of the tasks the revision added.
    #[serde(default)]
    pub added: Vec<String>,
    /// Ids of the tasks the revision removed.
    #[serde(default)]
    pub removed: Vec<String>,
    /// The tasks in both plans whose keys changed.
    #[serde(default)]
    pub changed: Vec<TaskChangeDto>,
}

/// One key whose value a revision changed, each side as TOML text; `None` on
/// the side where the key is absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyChangeDto {
    /// The key, such as `verify` or `files`.
    pub key: String,
    /// Its value before the revision.
    pub before: Option<String>,
    /// Its value after the revision.
    pub after: Option<String>,
}

/// The keys of one task that a revision changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskChangeDto {
    /// The task id.
    pub id: String,
    /// Its changed keys.
    pub keys: Vec<KeyChangeDto>,
}

/// Outcome returned by `create_plan`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CreatePlanOutcome {
    /// The plan was created successfully.
    Created {
        /// The plan slug (id).
        slug: String,
        /// Workspace-relative path to the plan directory.
        path: String,
    },
    /// A plan with this slug already exists.
    AlreadyExists {
        /// The slug of the existing plan.
        slug: String,
    },
    /// The generated starter source was rejected by the validator.
    Rejected {
        /// Validation report describing why creation was blocked.
        validation: PlanValidationDto,
    },
}

/// A full plan document.
#[derive(Debug, Clone)]
pub struct Plan {
    /// Stable plan identifier.
    pub id: String,
    /// Human-readable plan title.
    pub title: String,
    /// Longer description of the plan goal and scope.
    pub description: String,
    /// Ordered task list belonging to the plan.
    pub tasks: Vec<PlanTask>,
}

impl Plan {
    /// Construct an empty plan with the provided metadata.
    #[must_use]
    pub const fn new(id: String, title: String, description: String) -> Self {
        Self {
            id,
            title,
            description,
            tasks: Vec::new(),
        }
    }

    /// Append one task to the plan's ordered task list.
    pub fn add_task(&mut self, task: PlanTask) {
        self.tasks.push(task);
    }

    /// Validate the plan for common issues.
    ///
    /// # Errors
    ///
    /// Returns a list of validation errors when the plan ID or title is blank,
    /// or when any task has a blank ID.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if self.id.trim().is_empty() {
            errors.push("plan id must not be empty".into());
        }
        if self.title.trim().is_empty() {
            errors.push("plan title must not be empty".into());
        }
        for task in &self.tasks {
            if task.id.trim().is_empty() {
                errors.push(format!(
                    "task id must not be empty (description: {})",
                    task.description
                ));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// A plan task entry.
#[derive(Debug, Clone)]
pub struct PlanTask {
    /// Stable task identifier within the plan.
    pub id: String,
    /// Human-readable task description.
    pub description: String,
    /// Complexity tier used for cost projection and budget allocation.
    pub tier: String,
    /// Optional preferred model used when inferring an omitted tier.
    pub model_hint: Option<String>,
    /// IDs of tasks that must complete before this task can start.
    pub depends_on: Vec<String>,
    /// Files or paths expected to be touched by the task.
    pub files: Vec<String>,
    /// Whether the task has already been completed.
    pub completed: bool,
}
