//! Parse `tasks.toml` into structured task definitions with tiers, operating
//! frequencies, context, dependencies, model hints, and per-task verification
//! pipelines.
//!
//! This is the bridge between the plan generator output and the orchestrator.
//! It reads the extended task format (with `tier`, `model_hint`, `context`,
//! and `verify` sections) and produces [`TaskDef`]s that the executor uses
//! to select models, assemble context, and verify results.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::Path;

use crate::orchestrator::ReplanStrategy;
use crate::task_accept::TaskAccept;
use anyhow::{Context as _, Result};
use roko_agent::safety::contract::{AgentContract, ContractLoadMode, RoleCapabilities};
use roko_core::config::schema::RokoConfig;
use roko_core::{OperatingFrequency, TaskDomain, TaskHints, TaskTier, WorkspaceKind};
use roko_gate::AcceptanceContract;
use roko_std::denied_tools_for_role;
use serde::{Deserialize, Deserializer, Serialize};

/// Parsed `[meta]` section of tasks.toml.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskMeta {
    pub plan: String,
    /// The plan's name for people (gap-c2efe7): its run's title, its batch
    /// branch's description, and the subject of a one-task plan's accepted
    /// commit. Never part of an agent's prompt. Unset, the plan is named by
    /// its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub iteration: u32,
    #[serde(default)]
    pub total: u32,
    #[serde(default)]
    pub done: u32,
    #[serde(default)]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    /// Tasks of this plan that may run at the same time. Omitted, the plan
    /// runs as wide as its DAG allows when every task that can write
    /// declares its `files`, and one task at a time otherwise
    /// ([`crate::plan_policy::plan_max_parallel`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_parallel: Option<u32>,
    #[serde(default)]
    pub estimated_total_minutes: u32,
    /// When `true`, skip the enrichment pipeline and transition directly to
    /// implementing.  Useful for pre-authored plans where tasks.toml already
    /// contains complete definitions. The plan's tasks run unenriched: their
    /// prompts load no workspace map, `tasks.toml`, workspace context or plan
    /// brief (bug-19ae56).
    #[serde(default)]
    pub skip_enrichment: bool,
    /// What a run of this plan does when a task fails. Overrides
    /// `[conductor] plan_failure_policy`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_policy: Option<roko_core::config::PlanFailurePolicy>,
    /// Whether this plan's tasks run the workspace's required
    /// `[[gates.rungs]]` after their own verify steps. `false` opts the plan
    /// out; unset runs them ([`Self::runs_workspace_rungs`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_rungs: Option<bool>,
    /// The whole-plan gate (gap-60233f): steps that check the plan's
    /// integrated result once every task has passed, in the same shape as a
    /// task's `[[task.verify]]`. Unset, a Cargo workspace checks formatting,
    /// lints and tests over the crates the plan affects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verify: Vec<VerifyStep>,
    /// Whether the whole-plan check runs from no build trees at all
    /// (gap-dc24dd). Under `--worktree-per-task` it runs on the plan's
    /// delivery merge in the workspace's regression checkout, which by default
    /// keeps what earlier deliveries built there and gets a warm copy of the
    /// person's checkout's build trees, for speed; cold, the checkout's
    /// git-ignored files and the regression's cargo target dir are cleared
    /// first. A plan that ships, such as a project's last phase, sets it: a
    /// check run only on warm trees can pass on build state no clean checkout
    /// reproduces, such as a step that uses what a later step builds. Without
    /// per-task worktrees the check runs in the shared working tree, which is
    /// the person's and is never cleared: there it only logs a warning.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cold_verify: bool,
    /// Whether a person approves each verified task before its work merges
    /// (gap-0d64d5, `approval = "per_task"`). Unset, nothing is held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalMode>,
    /// Whether the plan's implementer tasks may have no verify step. Such a
    /// task runs and ends unverified, and its plan does not succeed. `roko
    /// run` sets it in a workspace that no gate can check (bug-1410e8).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_unverified: bool,
    /// What the plan's agents do with a tool call that acts on the outside
    /// world (9131): `allow`, `stage` (hold it for a person's approval) or
    /// `deny`. A chat host's `roko run` sets `stage`. Unset, each task's
    /// domain decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outbound: Option<roko_core::tool::OutboundPolicy>,
    /// The checks of the plan's source that it does not keep as verify
    /// steps, each `"SC<n>: <why>"` (gap-dc5d7c). Plan generation numbers
    /// the source's checks and asks the planner to keep each one or say
    /// here why not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped_checks: Vec<String>,
    /// The workspace documents the plan is written from, such as the spec a
    /// chat host named with `spec_path` (bug-60ad88). Plan generation has
    /// every task read them, and `plan validate` warns about a task that does
    /// not (PLAN_061).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
}

/// When a plan's verified tasks wait for a person's approval before their
/// work merges into the plan branch (`[meta] approval`, gap-0d64d5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    /// Nothing waits: verified work merges at once.
    None,
    /// Each verified task waits, with its diff, until someone approves or
    /// rejects it.
    PerTask,
}

impl TaskMeta {
    /// Whether each verified task of this plan waits for a person's
    /// approval before its work merges.
    #[must_use]
    pub fn holds_each_task_for_approval(&self) -> bool {
        self.approval == Some(ApprovalMode::PerTask)
    }

    /// Whether this plan's tasks run the workspace's required
    /// `[[gates.rungs]]`: yes unless `[meta] workspace_rungs = false`.
    #[must_use]
    pub fn runs_workspace_rungs(&self) -> bool {
        self.workspace_rungs != Some(false)
    }
}

/// A single task definition.
#[derive(Debug, Clone, Serialize)]
pub struct TaskDef {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub role: Option<String>,
    pub status: String,
    /// Task complexity tier: mechanical, focused, integrative, architectural.
    pub tier: String,
    /// Optional operating frequency override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency: Option<OperatingFrequency>,
    /// Suggested model for this task.
    pub model_hint: Option<String>,
    /// Explicit replan strategy override for this task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replan_strategy: Option<ReplanStrategy>,
    /// Maximum lines of change.
    pub max_loc: Option<u32>,
    /// Files this task modifies.
    pub files: Vec<String>,
    /// Tool names this task is allowed to use.
    pub allowed_tools: Option<Vec<String>>,
    /// Tool names this task is forbidden to use.
    pub denied_tools: Option<Vec<String>>,
    /// MCP server names this task needs.
    pub mcp_servers: Option<Vec<String>>,
    /// Task IDs this task depends on.
    pub depends_on: Vec<String>,
    /// Plan IDs this task depends on before dispatching.
    pub depends_on_plan: Vec<String>,
    /// Subtasks created when this task is decomposed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_into: Option<Vec<String>>,
    /// Surgical context specification.
    pub context: Option<TaskContext>,
    /// Verification pipeline.
    pub verify: Vec<VerifyStep>,
    /// Per-attempt agent timeout in seconds; `0` uses
    /// `timeouts.agent_dispatch_secs`. On the Graph path, the retry of an
    /// attempt that ran out of time gets half again as long, up to four
    /// times this base.
    pub timeout_secs: u64,
    /// Maximum retry attempts for this task.
    pub max_retries: u32,
    /// Free-form acceptance criteria (legacy format, strings).
    pub acceptance: Vec<String>,
    /// Typed done-gate contract for self-hosting tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance_contract: Option<AcceptanceContract>,
    /// Planner-written acceptance tests (`[task.accept]`). A run pins them
    /// outside the working tree and runs them before `verify`
    /// ([`crate::task_accept`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accept: Option<TaskAccept>,
    /// Work domain — controls gate selection and git policy.
    pub domain: Option<TaskDomain>,
    /// Estimated wall-clock minutes for this task. Used by the critical-path
    /// ETA computation. Falls back to a configurable default (5 min) when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_minutes: Option<u32>,
    /// Crate directory names this task modifies. Used for cross-plan overlap
    /// analysis to detect merge conflicts before execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crates_touched: Option<Vec<String>>,
    /// Definition order index (0-based) from the TOML array. Used for
    /// tie-breaking in DAG resolution so tasks without dependency constraints
    /// execute in the order they were authored, not alphabetically.
    #[serde(default)]
    pub sequence: usize,
    /// The TSS v1 fields (`goal`, `non_goals`, `assumptions`,
    /// `open_questions` and `[task.hidden]`), each a top-level `[[task]]`
    /// key.
    #[serde(flatten)]
    pub spec: TaskSpec,
    /// Optional routing, gate, prompt and scheduling hints, each a top-level
    /// `[[task]]` key (`category`, `complexity_band`, `rung`, ...).
    #[serde(flatten)]
    pub hints: TaskHints,
}

impl TaskDef {
    /// Resolve the effective domain for this task: explicit > config default > None.
    #[must_use]
    pub fn effective_domain(&self, config_default: Option<&TaskDomain>) -> Option<TaskDomain> {
        self.domain.clone().or_else(|| config_default.cloned())
    }

    /// Where the task's attempts work (9134): its own `workspace`, else the
    /// `workspace` of the `[profiles.<domain>]` entry for its domain under
    /// `config`, else a git worktree.
    #[must_use]
    pub fn workspace_kind(&self, config: &RokoConfig) -> WorkspaceKind {
        if let Some(kind) = self.hints.workspace {
            return kind;
        }
        self.effective_domain(config.project.default_domain.as_ref())
            .and_then(|domain| config.domain_profile(&domain))
            .and_then(|profile| profile.workspace)
            .unwrap_or_default()
    }

    /// Whether the task declares planner-written acceptance tests
    /// (`[task.accept]`), which verify it like `verify` steps do.
    #[must_use]
    pub fn has_accept_tests(&self) -> bool {
        self.accept
            .as_ref()
            .is_some_and(|accept| !accept.files.is_empty())
    }

    /// The task's `types_to_define`, `formulas`, `imports`,
    /// `example_pattern` and `test_invariants` as a `## Specification`
    /// prompt section, or an empty string when it sets none of them.
    #[must_use]
    pub fn specification_section(&self) -> String {
        let hints = &self.hints;
        let body = roko_compose::templates::format_enhancements(
            &roko_compose::templates::TaskEnhancements {
                types_to_define: hints.types_to_define.clone().unwrap_or_default(),
                formulas: hints.formulas.clone().unwrap_or_default(),
                imports: hints.imports.clone().unwrap_or_default(),
                example_pattern: hints.example_pattern.clone(),
                test_invariants: hints.test_invariants.clone().unwrap_or_default(),
            },
        );
        if body.is_empty() {
            return String::new();
        }
        format!("\n## Specification\n{}\n", body.trim_end())
    }

    /// The task's TSS v1 fields as prompt sections, each only when set:
    /// `## Goal`, `## Non-goals`, `## Assumptions`, and `## Hidden tests`
    /// with the hook's interface and properties. The hook restates the spec,
    /// so the agent sees it; its suite is never shown.
    #[must_use]
    pub fn tss_sections(&self) -> String {
        let spec = &self.spec;
        let mut out = String::new();
        let goal = spec.goal.as_deref().map(str::trim).unwrap_or_default();
        if !goal.is_empty() {
            out.push_str("\n## Goal\n");
            out.push_str(goal);
            out.push('\n');
        }
        let lists = [
            ("Non-goals", &spec.non_goals),
            ("Assumptions", &spec.assumptions),
        ];
        for (heading, items) in lists {
            if items.is_empty() {
                continue;
            }
            out.push_str("\n## ");
            out.push_str(heading);
            out.push('\n');
            for item in items {
                out.push_str("- ");
                out.push_str(item);
                out.push('\n');
            }
        }
        if let Some(hidden) = &spec.hidden
            && (!hidden.interface.is_empty() || !hidden.properties.is_empty())
        {
            out.push_str("\n## Hidden tests\nA hidden test suite checks this task.\n");
            for item in &hidden.interface {
                out.push_str("- Interface: `");
                out.push_str(item);
                out.push_str("`\n");
            }
            for item in &hidden.properties {
                out.push_str("- Property: ");
                out.push_str(item);
                out.push('\n');
            }
        }
        out
    }

    /// The hints this task sets that `plan run` parses but does not act on
    /// yet, by `tasks.toml` key.
    #[must_use]
    pub fn unused_hints(&self) -> Vec<&'static str> {
        let hints = &self.hints;
        [
            ("parallel_group", hints.parallel_group.is_some()),
            ("exclusive_files", hints.exclusive_files.is_some()),
            ("tags", hints.tags.is_some()),
            ("dependency_tags", hints.dependency_tags.is_some()),
            ("fixture_keys", hints.fixture_keys.is_some()),
            ("sidecar_requirements", hints.sidecar_requirements.is_some()),
            ("integration_surfaces", hints.integration_surfaces.is_some()),
        ]
        .into_iter()
        .filter_map(|(key, set)| set.then_some(key))
        .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TaskDefSerde {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default = "default_tier")]
    pub tier: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency: Option<OperatingFrequency>,
    #[serde(default)]
    pub model_hint: Option<String>,
    #[serde(default)]
    pub replan_strategy: Option<ReplanStrategy>,
    #[serde(default, deserialize_with = "normalize_max_loc")]
    pub max_loc: Option<u32>,
    #[serde(default, alias = "write_files")]
    pub files: Vec<String>,
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default)]
    pub denied_tools: Option<Vec<String>>,
    #[serde(default)]
    pub mcp_servers: Option<Vec<String>>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub depends_on_plan: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_into: Option<Vec<String>>,
    #[serde(default)]
    pub context: Option<TaskContext>,
    #[serde(default)]
    pub verify: Vec<VerifyStep>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
    #[serde(default)]
    pub acceptance: Vec<String>,
    #[serde(default)]
    pub acceptance_contract: Option<AcceptanceContract>,
    #[serde(default)]
    pub accept: Option<TaskAccept>,
    #[serde(default)]
    pub domain: Option<TaskDomain>,
    #[serde(default)]
    pub estimated_minutes: Option<u32>,
    #[serde(default)]
    pub crates_touched: Option<Vec<String>>,
    #[serde(flatten)]
    pub spec: TaskSpec,
    #[serde(flatten)]
    pub hints: TaskHints,
}

impl From<TaskDefSerde> for TaskDef {
    fn from(raw: TaskDefSerde) -> Self {
        let context = with_context_files(raw.context, raw.hints.context_files.as_deref());
        let mut task = Self {
            id: raw.id,
            title: raw.title,
            description: raw.description,
            role: raw.role,
            status: raw.status,
            tier: raw.tier,
            frequency: raw.frequency,
            model_hint: raw.model_hint,
            replan_strategy: raw.replan_strategy,
            max_loc: raw.max_loc,
            files: raw.files,
            allowed_tools: raw.allowed_tools,
            denied_tools: raw.denied_tools,
            mcp_servers: raw.mcp_servers,
            depends_on: raw.depends_on,
            depends_on_plan: raw.depends_on_plan,
            split_into: raw.split_into,
            context,
            verify: raw.verify,
            timeout_secs: raw.timeout_secs.unwrap_or(0),
            max_retries: raw.max_retries,
            acceptance: raw.acceptance,
            acceptance_contract: raw.acceptance_contract,
            accept: raw.accept,
            domain: raw.domain,
            estimated_minutes: raw.estimated_minutes,
            crates_touched: raw.crates_touched,
            sequence: 0, // stamped by TasksFile::parse_str after deserialization
            spec: raw.spec,
            hints: raw.hints,
        };
        task.apply_role_tool_defaults();
        task
    }
}

/// `context` with each of a task's `context_files` added to its `read_files`
/// (`why = "context"`), unless it is listed there already. Re-reading a
/// serialized task adds nothing.
fn with_context_files(
    context: Option<TaskContext>,
    context_files: Option<&[String]>,
) -> Option<TaskContext> {
    let paths = context_files.unwrap_or_default();
    if paths.is_empty() {
        return context;
    }
    let mut context = context.unwrap_or_default();
    for path in paths {
        if !context.read_files.iter().any(|file| file.path == *path) {
            context.read_files.push(ReadFile {
                path: path.clone(),
                lines: None,
                why: default_why(),
            });
        }
    }
    Some(context)
}

/// Structural validation issue detected in a `tasks.toml` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskValidationIssue {
    /// A required field was missing or empty.
    MissingRequiredField {
        /// Task identifier being validated.
        task_id: String,
        /// Missing field name.
        field: &'static str,
    },
    /// A dependency points at a task or plan that does not exist.
    UnknownDependency {
        /// Task identifier being validated.
        task_id: String,
        /// Missing dependency identifier.
        dependency: String,
    },
    /// One or more tasks participate in a dependency cycle.
    CircularDependency {
        /// Task identifiers involved in the cycle.
        cycle: Vec<String>,
    },
    /// No task starts without dependencies.
    NoStartNode,
    /// Two tasks share the same ID.
    DuplicateId(String),
    /// A task ID contains whitespace or control characters.
    InvalidTaskId(String),
}

/// Non-blocking quality warning detected in a `tasks.toml` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskQualityWarning {
    /// Task description is likely too broad for surgical execution.
    LongDescription {
        /// Task identifier being checked.
        task_id: String,
        /// Number of words in the description.
        word_count: usize,
    },
    /// Task does not declare any files to read for context.
    MissingReadFiles {
        /// Task identifier being checked.
        task_id: String,
    },
    /// Task does not declare any executable verification commands.
    MissingVerify {
        /// Task identifier being checked.
        task_id: String,
    },
    /// Plan contains more tasks than we expect in one batch.
    TooManyTasks {
        /// Total task count in the plan.
        task_count: usize,
    },
    /// Task sets hints that `plan run` parses but does not act on yet
    /// ([`TaskDef::unused_hints`]).
    UnusedHints {
        /// Task identifier being checked.
        task_id: String,
        /// The hints' `tasks.toml` keys.
        fields: Vec<&'static str>,
    },
}

/// A task that is missing one or more modern `tasks.toml` fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModernFieldIssue {
    /// Task identifier being checked.
    pub task_id: String,
    /// Modern fields that are absent or empty.
    pub missing_fields: Vec<&'static str>,
}

impl std::fmt::Display for TaskValidationIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingRequiredField { task_id, field } => {
                write!(f, "{task_id}: missing required field `{field}`")
            }
            Self::UnknownDependency {
                task_id,
                dependency,
            } => {
                write!(f, "{task_id}: depends on unknown dependency `{dependency}`")
            }
            Self::CircularDependency { cycle } => {
                write!(f, "circular dependency detected: {}", cycle.join(" -> "))
            }
            Self::NoStartNode => write!(f, "no task without dependencies found"),
            Self::DuplicateId(id) => write!(
                f,
                "duplicate task id `{id}`: each [[task]] must have a unique id"
            ),
            Self::InvalidTaskId(id) => write!(
                f,
                "invalid task id `{id}`: must be non-empty with no whitespace or control characters"
            ),
        }
    }
}

impl std::fmt::Display for TaskQualityWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LongDescription {
                task_id,
                word_count,
            } => write!(
                f,
                "{task_id}: description is {word_count} words (>500); likely too coarse for ≤50 LOC changes"
            ),
            Self::MissingReadFiles { task_id } => {
                write!(
                    f,
                    "{task_id}: missing context.read_files; agent won't have file context"
                )
            }
            Self::MissingVerify { task_id } => {
                write!(
                    f,
                    "{task_id}: missing verify steps; no way to check completion"
                )
            }
            Self::TooManyTasks { task_count } => {
                write!(
                    f,
                    "plan has {task_count} tasks (>20); consider splitting it"
                )
            }
            Self::UnusedHints { task_id, fields } => write!(
                f,
                "{task_id}: sets {}, which plan run parses but does not act on yet",
                fields.join(", ")
            ),
        }
    }
}

impl std::fmt::Display for ModernFieldIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: missing modern fields: {}",
            self.task_id,
            self.missing_fields.join(", ")
        )
    }
}

impl<'de> Deserialize<'de> for TaskDef {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        TaskDefSerde::deserialize(deserializer).map(Into::into)
    }
}

fn default_status() -> String {
    "ready".into()
}

fn default_tier() -> String {
    "focused".into()
}

pub(crate) fn default_max_retries() -> u32 {
    3
}

/// Normalize `max_loc`: treat `Some(0)` as `None` (unlimited) since LLM-generated
/// plans often emit `max_loc = 0` as a default.
fn normalize_max_loc<'de, D>(deserializer: D) -> Result<Option<u32>, D::Error>
where
    D: Deserializer<'de>,
{
    let opt = Option::<u32>::deserialize(deserializer)?;
    Ok(opt.filter(|&v| v > 0))
}

fn is_valid_plan_dependency_reference(dependency: &str, current_plan: &str) -> bool {
    let dependency = dependency.trim();
    if dependency.is_empty() || dependency == current_plan {
        return false;
    }
    if dependency.starts_with('.') || dependency.starts_with('-') || dependency.contains("..") {
        return false;
    }

    dependency.chars().all(|ch| {
        !matches!(
            ch,
            '/' | '\\' | '\0' | '~' | '^' | ':' | '?' | '*' | '[' | '@'
        ) && !ch.is_whitespace()
            && !ch.is_control()
    })
}

fn infer_operating_frequency(description: Option<&str>) -> OperatingFrequency {
    let Some(description) = description else {
        return OperatingFrequency::Theta;
    };

    let description = description.to_ascii_lowercase();
    if description.contains("fix")
        || description.contains("quick")
        || description.contains("typo")
        || description.contains("rename")
    {
        OperatingFrequency::Gamma
    } else if description.contains("plan")
        || description.contains("design")
        || description.contains("architect")
        || description.contains("consolidate")
        || description.contains("dream")
    {
        OperatingFrequency::Delta
    } else {
        OperatingFrequency::Theta
    }
}

impl TaskDef {
    /// This task's tier, read by [`TaskTier::parse`]. A missing or unknown
    /// tier reads as focused.
    #[must_use]
    pub fn tier_class(&self) -> TaskTier {
        TaskTier::parse(&self.tier).unwrap_or_default()
    }

    /// Whether this task may benefit from pre-dispatch search context enrichment.
    ///
    /// Returns `true` for complex tiers (`architectural`, `integrative`) that
    /// typically benefit from real-world examples and best-practice documentation
    /// found via the Perplexity Sonar search API.
    #[must_use]
    pub fn needs_external_context(&self) -> bool {
        matches!(
            self.tier_class(),
            TaskTier::Integrative | TaskTier::Architectural
        )
    }

    /// Map the task to an operating frequency.
    ///
    /// If the task declares a frequency, use it. Otherwise infer it from the
    /// description:
    /// - contains `fix`, `quick`, `typo`, or `rename` → `Gamma`
    /// - contains `plan`, `design`, `architect`, `consolidate`, or `dream` → `Delta`
    /// - otherwise → `Theta`
    #[must_use]
    pub fn operating_frequency(&self) -> OperatingFrequency {
        self.frequency
            .unwrap_or_else(|| infer_operating_frequency(self.description.as_deref()))
    }

    /// Get the model to use for this task, falling back through:
    /// 1. model_hint from task definition (aliases like "sonnet" are normalized)
    /// 2. tier_models from config (if provided)
    /// 3. built-in tier defaults
    /// 4. provided fallback
    pub fn effective_model(
        &self,
        fallback: &str,
        tier_models: Option<&std::collections::HashMap<String, String>>,
    ) -> String {
        if let Some(ref hint) = self.model_hint {
            return normalize_model_alias(hint).to_owned();
        }
        let Some(tier) = TaskTier::parse(&self.tier) else {
            return fallback.into();
        };
        // Check config tier_models first
        if let Some(model) = tier_models.and_then(|models| models.get(tier.label())) {
            return model.clone();
        }
        // Built-in defaults
        match tier {
            TaskTier::Mechanical => "claude-haiku-4-5".into(),
            TaskTier::Focused | TaskTier::Integrative => "claude-sonnet-4-6".into(),
            TaskTier::Architectural => "claude-opus-4-6".into(),
        }
    }

    /// Whether this task is ready to execute (status = "ready" and all deps done).
    pub fn is_ready(&self, completed: &[String]) -> bool {
        self.status == "ready" && self.depends_on.iter().all(|dep| completed.contains(dep))
    }

    /// Whether this task is ready to execute, including cross-plan dependencies.
    pub fn is_ready_with_plan_deps(
        &self,
        completed_tasks: &[String],
        completed_plans: &[String],
    ) -> bool {
        self.is_ready(completed_tasks)
            && self
                .depends_on_plan
                .iter()
                .all(|dep| completed_plans.contains(dep))
    }

    /// Apply role-specific tool defaults after TOML parsing.
    ///
    /// Explicit task settings take precedence over role defaults.
    fn apply_role_tool_defaults(&mut self) {
        if self.denied_tools.is_some() {
            return;
        }

        if let Some(denied) = self.role.as_deref().and_then(denied_tools_for_role) {
            self.denied_tools = Some(denied.iter().map(|tool| (*tool).to_string()).collect());
        }
    }
}

/// Roles a plan task may declare in `role`: those with a bundled safety
/// contract, as a role without one gets no tools at dispatch. Plan
/// validation, plan generation and `roko run --role` all read this one list
/// (bug-db607b).
pub const PLAN_TASK_ROLES: &[&str] = &[
    "implementer",
    "researcher",
    "strategist",
    "architect",
    "reviewer",
    "quick-reviewer",
    "scribe",
    "auditor",
    "auto-fixer",
];

/// What a task in `role` may do when it does not narrow its own tools.
///
/// The role's bundled safety contract is the source of truth for role
/// capability; it is loaded with the same fail-closed fallback dispatch uses
/// and combined with the role's default task-level denials
/// ([`denied_tools_for_role`]), exactly as dispatch composes them. Plan
/// generation prompts and plan validation derive from this.
#[must_use]
pub fn role_capabilities(role: &str) -> RoleCapabilities {
    let role_denied: Option<Vec<String>> = denied_tools_for_role(role)
        .map(|tools| tools.iter().map(|tool| (*tool).to_string()).collect());
    AgentContract::load_for_role_with_mode(role, ContractLoadMode::RestrictedFallback)
        .unwrap_or_else(|_| AgentContract::restricted(role))
        .with_tool_restrictions(None, role_denied.as_deref())
        .capabilities()
}

/// A task that declares output `files` its role is not allowed to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyRoleWithFiles {
    /// Offending task id.
    pub task_id: String,
    /// The task's role.
    pub role: String,
    /// The files the task declares.
    pub files: Vec<String>,
}

impl std::fmt::Display for ReadOnlyRoleWithFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let writers: Vec<&str> = PLAN_TASK_ROLES
            .iter()
            .copied()
            .filter(|role| role_capabilities(role).write)
            .collect();
        write!(
            f,
            "task '{}' declares files [{}] but role '{}' cannot write files \
             (write_file/edit_file are denied to it); use a writing role ({}) \
             or remove `files`",
            self.task_id,
            self.files.join(", "),
            self.role,
            writers.join(", ")
        )
    }
}

/// Normalize a model alias to its full model identifier.
///
/// Short aliases like `"haiku"`, `"sonnet"`, `"opus"` are accepted in
/// `model_hint` fields for convenience, but the executor and API require the
/// full `claude-*` identifiers. This function maps the known short forms and
/// passes everything else through unchanged.
///
/// This is called at execution time inside [`TaskDef::effective_model`] so
/// that plans written with short aliases work correctly without needing to be
/// regenerated.
pub fn normalize_model_alias(hint: &str) -> &str {
    match hint.trim() {
        "haiku" => "claude-haiku-4-5",
        "sonnet" => "claude-sonnet-4-6",
        "opus" => "claude-opus-4-6",
        other => other,
    }
}

/// Surgical context for a task.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TaskContext {
    /// Files to read (with optional line ranges).
    #[serde(default)]
    pub read_files: Vec<ReadFile>,
    /// Key symbols (types, functions) the agent should know about.
    #[serde(default)]
    pub symbols: Vec<String>,
    /// What NOT to do.
    #[serde(default)]
    pub anti_patterns: Vec<String>,
    /// Context from prior failed attempts.
    #[serde(default)]
    pub prior_failures: Vec<String>,
    /// Reviewed reason for intentionally staging/limiting a detected
    /// cross-crate impact. This acknowledges a diagnostic; it never disables
    /// runtime impact analysis or expands the writable scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impact_acknowledgement: Option<String>,
}

/// A file to read as context, with optional line range.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadFile {
    pub path: String,
    #[serde(default)]
    pub lines: Option<String>,
    #[serde(default = "default_why")]
    pub why: String,
}

fn default_why() -> String {
    "context".into()
}

/// The TSS v1 fields of a task (S07 §4.1): the outcome it is for, what it
/// must leave alone, what its planner assumed or could not settle, and the
/// hidden-test hook. Each is a top-level `[[task]]` key, and a field left
/// unset is not written back, so a `tasks.toml` without them rewrites
/// unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSpec {
    /// One sentence stating the observable outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    /// Scope exclusions ("do not change the public signature of X").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub non_goals: Vec<String>,
    /// What the planner, or a refiner resolving an ambiguity, assumed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assumptions: Vec<String>,
    /// Questions the planner could not settle. A task with any keeps its
    /// plan from running until the author answers them in the spec and
    /// deletes them (PLAN_045).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_questions: Vec<String>,
    /// `[task.hidden]`: what a hidden test suite targets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<TaskHidden>,
}

/// `[task.hidden]` (TSS v1): the public surface and the properties a hidden
/// test suite targets. It restates the spec, so the agent sees it; it never
/// holds tests.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskHidden {
    /// `"auto"`, `"none"` or a suite id. Never shown to the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suite: Option<String>,
    /// The public surface the suite calls (`path::symbol`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interface: Vec<String>,
    /// The properties the suite checks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub properties: Vec<String>,
}

/// What a verify step does on the unchanged base (TSS v1 `expect`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifyExpect {
    /// The step fails until the task's change lands: a feature or a fix.
    FailOnBase,
    /// The step passes on the base as well: a refactor's regression check.
    PassOnBase,
}

/// One step in the per-task verification pipeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyStep {
    /// Phase: structural, compile, test, integration.
    #[serde(default)]
    pub phase: String,
    /// Shell command to run. Exit 0 = pass.
    pub command: String,
    /// Message to show on failure.
    #[serde(default)]
    pub fail_msg: Option<String>,
    /// Timeout in milliseconds.
    #[serde(default = "default_verify_timeout")]
    pub timeout_ms: u64,
    /// Paths this step reads, relative to the working tree; a directory
    /// covers what it holds. Tasks that share the tree and write elsewhere
    /// may edit while the step runs. Omitted, the scope is inferred from
    /// `command`, and a command whose reads are unknown reads the whole
    /// project, so it waits for every sibling that is mid-edit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<String>,
    /// The acceptance criteria this step checks, by id (`AC1`, ...): an
    /// explicit `ACn:` prefix of an `acceptance` item, or else its position
    /// (TSS v1).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub covers: Vec<String>,
    /// What the step does on the unchanged base (TSS v1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<VerifyExpect>,
}

pub(crate) fn default_verify_timeout() -> u64 {
    roko_core::config::TimeoutConfig::default()
        .gate_test()
        .as_secs()
        .saturating_mul(1000)
}

/// A workspace gate rung (`[[gates.rungs]]`) as a verify step whose phase is
/// the rung's name.
impl From<&roko_core::config::GateRungConfig> for VerifyStep {
    fn from(rung: &roko_core::config::GateRungConfig) -> Self {
        Self {
            phase: rung.name.clone(),
            command: rung.command.clone(),
            fail_msg: None,
            timeout_ms: rung.timeout_secs.saturating_mul(1_000),
            scope: Vec::new(),
            covers: Vec::new(),
            expect: None,
        }
    }
}

// ─── The keys of a tasks.toml ────────────────────────────────────────────────

/// Every `[[task]]` key: the fields of [`TaskDef`] as `tasks.toml` spells
/// them (with `write_files`, the alias of `files`) and those of its
/// flattened [`TaskSpec`] and [`TaskHints`], plus `sequence`, which
/// [`TasksFile::write`] writes and parsing stamps again. Three keys are read
/// by tools rather than by `plan run`: `gate_rung` and `deferral` by `plan
/// validate` (PLAN_007, PLAN_026) and `closes` by `tools/work.py sync`.
///
/// `plan validate` warns about any other key (PLAN_043), and plan
/// generation corrects near misses against this set.
pub const TASK_KEYS: &[&str] = &[
    "id",
    "title",
    "description",
    "role",
    "status",
    "tier",
    "frequency",
    "model_hint",
    "replan_strategy",
    "max_loc",
    "files",
    "write_files",
    "allowed_tools",
    "denied_tools",
    "mcp_servers",
    "depends_on",
    "depends_on_plan",
    "split_into",
    "context",
    "verify",
    "timeout_secs",
    "max_retries",
    "acceptance",
    "acceptance_contract",
    "accept",
    "domain",
    "estimated_minutes",
    "crates_touched",
    "sequence",
    // TSS v1: `TaskSpec`
    "goal",
    "non_goals",
    "assumptions",
    "open_questions",
    "hidden",
    // `roko_core::TaskHints`
    "category",
    "complexity_band",
    "reasoning_level",
    "speed_priority",
    "preferred_model",
    "preferred_provider",
    "escalate_on_retry",
    "rung",
    "quality_profile",
    "test_invariants",
    "context_weight",
    "skills",
    "example_pattern",
    "context_files",
    "plan_section",
    "types_to_define",
    "formulas",
    "imports",
    "research_before_edit",
    "workspace",
    "parallel_group",
    "exclusive_files",
    "tags",
    "dependency_tags",
    "fixture_keys",
    "sidecar_requirements",
    "integration_surfaces",
    // Read by tools, not by `plan run`.
    "gate_rung",
    "deferral",
    "closes",
];

/// Every `[task.context]` key ([`TaskContext`]).
pub const CONTEXT_KEYS: &[&str] = &[
    "read_files",
    "symbols",
    "anti_patterns",
    "prior_failures",
    "impact_acknowledgement",
];

/// Every key of a `[[task.verify]]` or `[[meta.verify]]` step ([`VerifyStep`]).
pub const VERIFY_KEYS: &[&str] = &[
    "phase",
    "command",
    "fail_msg",
    "timeout_ms",
    "scope",
    "covers",
    "expect",
];

/// Every `[meta]` key: the fields of [`TaskMeta`], plus `queue_kind`,
/// `queue_schema` and `kind`, by which `plan validate` recognises an
/// architecture queue, and `hidden_suites`, by which the spec-quality score
/// counts SQ12 (`roko_gate::spec_quality`, sq-3).
pub const META_KEYS: &[&str] = &[
    "plan",
    "title",
    "iteration",
    "total",
    "done",
    "status",
    "superseded_by",
    "max_parallel",
    "estimated_total_minutes",
    "skip_enrichment",
    "failure_policy",
    "workspace_rungs",
    "verify",
    "cold_verify",
    "approval",
    "allow_unverified",
    "outbound",
    "dropped_checks",
    "sources",
    // Read by `plan validate` and the spec-quality score.
    "queue_kind",
    "queue_schema",
    "kind",
    "hidden_suites",
];

/// Misspellings of `tasks.toml` keys that plan generators write, and the key
/// each one means.
const KEY_TYPOS: &[(&str, &str)] = &[
    ("pha", "phase"),
    ("phas", "phase"),
    ("cmd", "command"),
    ("comand", "command"),
    ("commnad", "command"),
    ("commmand", "command"),
    ("descrption", "description"),
    ("descripion", "description"),
    ("desc", "description"),
    ("stat", "status"),
    ("staus", "status"),
    ("tite", "title"),
    ("titl", "title"),
    ("modle_hint", "model_hint"),
    ("model", "model_hint"),
    ("modelhint", "model_hint"),
    ("depnds_on", "depends_on"),
    ("dependson", "depends_on"),
    ("depend_on", "depends_on"),
    ("filse", "files"),
    ("fles", "files"),
    ("verfy", "verify"),
    ("verfiy", "verify"),
    ("tiemout_secs", "timeout_secs"),
    ("fail_message", "fail_msg"),
    ("failure_msg", "fail_msg"),
    ("timeout", "timeout_ms"),
    // Singular/plural variants
    ("denied_tool", "denied_tools"),
    ("deni_tools", "denied_tools"),
    ("allowed_tool", "allowed_tools"),
    ("mcp_server", "mcp_servers"),
    ("file", "files"),
    ("write_file", "write_files"),
    // Truncated field names
    ("stus", "status"),
    ("rol", "role"),
    ("tie", "tier"),
    ("tit", "title"),
    ("max_lo", "max_loc"),
    ("model_hin", "model_hint"),
    ("depends_o", "depends_on"),
    ("timeout_sec", "timeout_secs"),
    ("max_retrie", "max_retries"),
    // Common misspellings
    ("discription", "description"),
    ("dependancies", "depends_on"),
    ("dependecies", "depends_on"),
];

/// The key of `known` that `field` most likely means: its entry in the typo
/// table, or else the nearest key within two edits. `None` when no key is
/// close.
#[must_use]
pub fn suggest_field_correction(field: &str, known: &[&str]) -> Option<String> {
    if let Some((_, correction)) = KEY_TYPOS
        .iter()
        .find(|(typo, correction)| *typo == field && known.contains(correction))
    {
        return Some((*correction).to_string());
    }
    let mut best: Option<(&str, usize)> = None;
    for &known_field in known {
        let dist = strsim_distance(field, known_field);
        if dist > 0 && dist <= 2 && best.is_none_or(|(_, best_dist)| dist < best_dist) {
            best = Some((known_field, dist));
        }
    }
    best.map(|(key, _)| key.to_string())
}

/// Levenshtein distance between two byte strings.
fn strsim_distance(a: &str, b: &str) -> usize {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    let m = a_bytes.len();
    let n = b_bytes.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(a_bytes[i - 1] != b_bytes[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

/// The full parsed tasks.toml.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TasksFile {
    pub meta: TaskMeta,
    #[serde(rename = "task")]
    pub tasks: Vec<TaskDef>,
}

impl TasksFile {
    /// Parse a tasks.toml file.
    pub fn parse(path: &Path) -> Result<Self> {
        let content =
            std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        Self::parse_str(&content).with_context(|| format!("parse tasks.toml at {}", path.display()))
    }

    /// Parse a `tasks.toml` payload from a string slice.
    pub fn parse_str(content: &str) -> Result<Self> {
        let mut parsed: Self = toml::from_str(content).context("parse tasks.toml")?;
        // Stamp definition order so DAG sort preserves author intent.
        for (i, task) in parsed.tasks.iter_mut().enumerate() {
            task.sequence = i;
        }
        Ok(parsed)
    }

    /// Parse a `tasks.toml` payload returned inline by an agent.
    pub fn parse_agent_output(content: &str) -> Result<Self> {
        let payload = extract_toml_payload(content);
        match Self::parse_str(&payload) {
            Ok(parsed) => Ok(parsed),
            Err(_) => {
                let repaired = repair_toml(content);
                Self::parse_str(&repaired).context("parse tasks.toml from agent output")
            }
        }
    }

    /// Get all tasks that are ready to execute (deps satisfied).
    pub fn ready_tasks(&self, completed: &[String]) -> Vec<&TaskDef> {
        self.tasks
            .iter()
            .filter(|t| t.is_ready(completed))
            .collect()
    }

    /// Get tasks grouped by dependency level (for parallel execution).
    /// Level 0 = no deps, Level 1 = depends only on level 0, etc.
    pub fn parallel_groups(&self) -> Vec<Vec<&TaskDef>> {
        let mut levels: Vec<Vec<&TaskDef>> = Vec::new();
        let mut assigned: HashMap<String, usize> = HashMap::new();

        // Keep assigning levels until all tasks are placed
        loop {
            let mut new_level = Vec::new();
            for task in &self.tasks {
                if assigned.contains_key(&task.id) {
                    continue;
                }
                // All deps must already be assigned
                let deps_satisfied = task.depends_on.iter().all(|d| assigned.contains_key(d));
                if deps_satisfied {
                    new_level.push(task);
                }
            }
            if new_level.is_empty() {
                break;
            }
            let level = levels.len();
            for task in &new_level {
                assigned.insert(task.id.clone(), level);
            }
            levels.push(new_level);
        }

        levels
    }

    /// Update dependency references when a new plan's tasks are added.
    /// If any task in THIS file references tasks from `other_plan`,
    /// and those tasks have been renumbered/renamed, update the refs.
    pub fn update_cross_refs(&mut self, old_id: &str, new_id: &str) {
        for task in &mut self.tasks {
            for dep in &mut task.depends_on {
                if dep == old_id {
                    *dep = new_id.to_string();
                }
            }
        }
    }

    /// Validate that all tasks have the full metadata required for execution (§11).
    ///
    /// Returns a list of validation issues (empty = valid).
    pub fn validate(&self) -> Vec<String> {
        let mut issues = Vec::new();
        for task in &self.tasks {
            let tid = &task.id;
            if TaskTier::parse(&task.tier).is_none() {
                issues.push(format!("{tid}: missing or unknown tier"));
            }
            if task.verify.is_empty() && !task.has_accept_tests() {
                issues.push(format!("{tid}: missing verify steps"));
            }
            if task
                .context
                .as_ref()
                .is_none_or(|c| c.read_files.is_empty())
            {
                issues.push(format!("{tid}: missing context.read_files"));
            }
        }
        issues.extend(
            self.validate_structure()
                .into_iter()
                .map(|issue| issue.to_string()),
        );
        issues
    }

    /// Non-blocking quality heuristics for generated plans.
    pub fn quality_warnings(&self) -> Vec<TaskQualityWarning> {
        let mut warnings = Vec::new();

        if self.tasks.len() > 20 {
            warnings.push(TaskQualityWarning::TooManyTasks {
                task_count: self.tasks.len(),
            });
        }

        for task in &self.tasks {
            if let Some(description) = task.description.as_deref() {
                let word_count = description.split_whitespace().count();
                if word_count > 500 {
                    warnings.push(TaskQualityWarning::LongDescription {
                        task_id: task.id.clone(),
                        word_count,
                    });
                }
            }

            if task
                .context
                .as_ref()
                .is_none_or(|c| c.read_files.is_empty())
            {
                warnings.push(TaskQualityWarning::MissingReadFiles {
                    task_id: task.id.clone(),
                });
            }

            if task.verify.is_empty() && !task.has_accept_tests() {
                warnings.push(TaskQualityWarning::MissingVerify {
                    task_id: task.id.clone(),
                });
            }

            let fields = task.unused_hints();
            if !fields.is_empty() {
                warnings.push(TaskQualityWarning::UnusedHints {
                    task_id: task.id.clone(),
                    fields,
                });
            }
        }

        warnings
    }

    /// Validate task definitions against the field schema.
    ///
    /// Checks that role, tier, and status values are from the known set,
    /// and that role-specific required fields are present. A tier is known
    /// when [`TaskTier::parse`] reads it (a label or an alias); an empty or
    /// `"unknown"` tier is left to [`Self::validate`].
    /// Returns a list of issues (empty = valid).
    pub fn validate_against_schema(&self) -> Vec<String> {
        const VALID_ROLES: &[&str] = PLAN_TASK_ROLES;
        const VALID_STATUSES: &[&str] =
            &["pending", "ready", "active", "done", "blocked", "skipped"];
        // Role -> required fields
        const IMPLEMENTER_REQUIRED: &[&str] = &["verify", "files"];

        let mut issues = Vec::new();

        for (index, task) in self.tasks.iter().enumerate() {
            let tid = task.id.trim();
            let task_label = if tid.is_empty() {
                format!("task #{}", index + 1)
            } else {
                tid.to_string()
            };
            let role = task.role.as_deref().unwrap_or("implementer");

            if tid.is_empty() {
                issues.push(format!("{task_label}: missing 'id'"));
            }
            if task.title.trim().is_empty() {
                issues.push(format!("{task_label}: missing 'title'"));
            }

            // Check role is valid.
            if !VALID_ROLES.contains(&role) {
                issues.push(format!(
                    "{task_label}: unknown role '{role}' (valid: {})",
                    VALID_ROLES.join(", ")
                ));
            }

            // Check required fields for implementer role.
            if role == "implementer" {
                for &field in IMPLEMENTER_REQUIRED {
                    let missing = match field {
                        "verify" => {
                            task.verify.is_empty()
                                && !task.has_accept_tests()
                                && !self.meta.allow_unverified
                        }
                        "files" => task.files.is_empty(),
                        _ => false,
                    };
                    if missing {
                        issues.push(format!(
                            "{task_label}: missing '{field}' (required for role '{role}')"
                        ));
                    }
                }
            }

            // Check tier is valid.
            if !task.tier.is_empty()
                && task.tier != "unknown"
                && TaskTier::parse(&task.tier).is_none()
            {
                let valid = TaskTier::ALL.map(TaskTier::label);
                issues.push(format!(
                    "{task_label}: unknown tier '{}' (valid: {})",
                    task.tier,
                    valid.join(", ")
                ));
            }

            // Check status is valid.
            if !task.status.is_empty() && !VALID_STATUSES.contains(&task.status.as_str()) {
                issues.push(format!(
                    "{task_label}: unknown status '{}' (valid: {})",
                    task.status,
                    VALID_STATUSES.join(", ")
                ));
            }

            // Check numeric bounds.
        }

        // The whole-plan gate's steps need a command, like a task's.
        for (index, step) in self.meta.verify.iter().enumerate() {
            if step.command.trim().is_empty() {
                issues.push(format!("meta: verify step #{} has no 'command'", index + 1));
            }
        }

        issues
    }

    /// Tasks that declare output `files` although their role cannot write.
    ///
    /// Capability comes from [`role_capabilities`], so this agrees with what
    /// dispatch enforces. Unknown roles are left to
    /// [`validate_against_schema`](Self::validate_against_schema).
    pub fn write_capability_issues(&self) -> Vec<ReadOnlyRoleWithFiles> {
        self.tasks
            .iter()
            .filter(|task| !task.files.is_empty())
            .filter_map(|task| {
                let role = task.role.as_deref().unwrap_or("implementer");
                (PLAN_TASK_ROLES.contains(&role) && !role_capabilities(role).write).then(|| {
                    ReadOnlyRoleWithFiles {
                        task_id: task.id.clone(),
                        role: role.to_string(),
                        files: task.files.clone(),
                    }
                })
            })
            .collect()
    }

    /// Validate that the raw `tasks.toml` still carries the modern task
    /// fields: `tier`, `context.read_files`, `verify` and `depends_on`. A
    /// `model_hint` is not one: role and tier route a task.
    pub fn validate_modern_fields(path: &Path) -> Result<Vec<ModernFieldIssue>> {
        let content =
            std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        validate_modern_fields_content(&content)
            .with_context(|| format!("parse modern field keys at {}", path.display()))
    }

    /// Validate the task graph structure required for execution.
    pub fn validate_structure(&self) -> Vec<TaskValidationIssue> {
        let mut issues = Vec::new();
        let task_ids: HashSet<&str> = self.tasks.iter().map(|task| task.id.as_str()).collect();

        if task_ids.len() != self.tasks.len() {
            let mut seen: HashSet<&str> = HashSet::new();
            for task in &self.tasks {
                if !seen.insert(task.id.as_str()) {
                    issues.push(TaskValidationIssue::DuplicateId(task.id.clone()));
                }
            }
        }

        for task in &self.tasks {
            if !task.id.is_empty() && task.id.chars().any(|c| c.is_control() || c.is_whitespace()) {
                issues.push(TaskValidationIssue::InvalidTaskId(task.id.clone()));
            }
        }

        let current_plan = self.meta.plan.trim();

        for task in &self.tasks {
            let tid = task.id.trim();
            if tid.is_empty() {
                issues.push(TaskValidationIssue::MissingRequiredField {
                    task_id: task.id.clone(),
                    field: "id",
                });
            }
            if task.title.trim().is_empty() {
                issues.push(TaskValidationIssue::MissingRequiredField {
                    task_id: task.id.clone(),
                    field: "title",
                });
            }
            if task
                .description
                .as_ref()
                .is_none_or(|description| description.trim().is_empty())
            {
                issues.push(TaskValidationIssue::MissingRequiredField {
                    task_id: task.id.clone(),
                    field: "description",
                });
            }

            for dependency in &task.depends_on {
                if !task_ids.contains(dependency.as_str()) {
                    issues.push(TaskValidationIssue::UnknownDependency {
                        task_id: task.id.clone(),
                        dependency: dependency.clone(),
                    });
                }
            }

            for dependency in &task.depends_on_plan {
                if !is_valid_plan_dependency_reference(dependency, current_plan) {
                    issues.push(TaskValidationIssue::UnknownDependency {
                        task_id: task.id.clone(),
                        dependency: dependency.clone(),
                    });
                }
            }
        }

        if !self.tasks.iter().any(|task| task.depends_on.is_empty()) {
            issues.push(TaskValidationIssue::NoStartNode);
        }

        let mut valid_deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for task in &self.tasks {
            valid_deps.insert(
                task.id.clone(),
                task.depends_on
                    .iter()
                    .filter(|dep| task_ids.contains(dep.as_str()))
                    .cloned()
                    .collect(),
            );
        }

        let cycles = detect_cycle_nodes(&valid_deps);
        if !cycles.is_empty() {
            issues.push(TaskValidationIssue::CircularDependency { cycle: cycles });
        }

        issues
    }
}

/// Detect every node that participates in a cycle.
///
/// Input edges are expressed as `node -> direct dependencies`.
/// The returned node list is sorted for deterministic diagnostics.
#[must_use]
pub fn detect_cycle_nodes<N>(deps: &BTreeMap<N, BTreeSet<N>>) -> Vec<N>
where
    N: Clone + Ord,
{
    fn dfs<'a, N>(
        node: &'a N,
        deps: &'a BTreeMap<N, BTreeSet<N>>,
        state: &mut BTreeMap<&'a N, u8>,
        stack: &mut Vec<&'a N>,
        positions: &mut BTreeMap<&'a N, usize>,
        cycle_nodes: &mut BTreeSet<N>,
    ) where
        N: Clone + Ord,
    {
        state.insert(node, 1);
        positions.insert(node, stack.len());
        stack.push(node);

        if let Some(children) = deps.get(node) {
            for child in children {
                match state.get(child).copied().unwrap_or(0) {
                    0 => dfs(child, deps, state, stack, positions, cycle_nodes),
                    1 => {
                        if let Some(start) = positions.get(child).copied() {
                            for entry in &stack[start..] {
                                cycle_nodes.insert((*entry).clone());
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        stack.pop();
        positions.remove(node);
        state.insert(node, 2);
    }

    let mut state: BTreeMap<&N, u8> = BTreeMap::new();
    let mut stack: Vec<&N> = Vec::new();
    let mut positions: BTreeMap<&N, usize> = BTreeMap::new();
    let mut cycle_nodes: BTreeSet<N> = BTreeSet::new();

    for node in deps.keys() {
        if state.get(node).copied().unwrap_or(0) == 0 {
            dfs(
                node,
                deps,
                &mut state,
                &mut stack,
                &mut positions,
                &mut cycle_nodes,
            );
        }
    }

    cycle_nodes.into_iter().collect()
}

// ─── Typed plan mutation protocol ────────────────────────────────────────────

/// A typed, auditable mutation to a [`TasksFile`].
///
/// Using this enum instead of ad-hoc string assignments ensures all status
/// changes are consistent, searchable, and validated at compile time.
///
/// # Usage
///
/// ```rust,ignore
/// use roko_cli::task_parser::{PlanMutation, TasksFile};
///
/// let mut tasks = TasksFile::parse(path)?;
/// let changed = tasks.apply_mutation(PlanMutation::MarkTaskDone {
///     task_id: "T1".to_string(),
/// });
/// if changed {
///     tasks.write(path)?;
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanMutation {
    /// Mark a task as successfully completed.
    MarkTaskDone {
        /// The `id` field of the task to mark done.
        task_id: String,
    },
    /// Mark a task as having failed (terminal failure, retries exhausted).
    MarkTaskFailed {
        /// The `id` field of the task to mark failed.
        task_id: String,
        /// Human-readable reason for the failure.
        reason: String,
    },
    /// Skip a task without executing it.
    SkipTask {
        /// The `id` field of the task to skip.
        task_id: String,
    },
    /// Reset a task back to `pending` so the runner will retry it.
    RetryTask {
        /// The `id` field of the task to retry.
        task_id: String,
    },
    /// Set an arbitrary status string on a task.
    ///
    /// Prefer the typed variants above when possible.  This escape hatch
    /// is provided for callers that need to set intermediate states (e.g.
    /// `"active"`) that are not terminal lifecycle events.
    UpdateTaskStatus {
        /// The `id` field of the task to update.
        task_id: String,
        /// Raw status string (e.g. `"active"`, `"blocked"`).
        status: String,
    },
}

impl PlanMutation {
    /// The canonical status string this mutation produces.
    #[must_use]
    pub fn target_status(&self) -> Option<&str> {
        match self {
            Self::MarkTaskDone { .. } => Some("done"),
            Self::MarkTaskFailed { .. } => Some("failed"),
            Self::SkipTask { .. } => Some("skipped"),
            Self::RetryTask { .. } => Some("pending"),
            Self::UpdateTaskStatus { status, .. } => Some(status.as_str()),
        }
    }

    /// The task ID targeted by this mutation.
    #[must_use]
    pub fn task_id(&self) -> &str {
        match self {
            Self::MarkTaskDone { task_id }
            | Self::MarkTaskFailed { task_id, .. }
            | Self::SkipTask { task_id }
            | Self::RetryTask { task_id }
            | Self::UpdateTaskStatus { task_id, .. } => task_id.as_str(),
        }
    }
}

impl TasksFile {
    /// Apply a [`PlanMutation`] to this [`TasksFile`] in memory.
    ///
    /// Returns `true` if the mutation changed any task, `false` if the
    /// targeted task was not found or was already in the target state.
    ///
    /// After applying mutations, call [`TasksFile::write`] to persist to disk.
    pub fn apply_mutation(&mut self, mutation: PlanMutation) -> bool {
        let task_id = mutation.task_id().to_string();
        let target_status = match mutation.target_status() {
            Some(s) => s.to_string(),
            None => return false,
        };

        let Some(task) = self.tasks.iter_mut().find(|t| t.id == task_id) else {
            tracing::warn!(
                task_id = %task_id,
                "apply_mutation: task not found, skipping"
            );
            return false;
        };

        if task.status == target_status {
            return false;
        }

        tracing::debug!(
            task_id = %task_id,
            from = %task.status,
            to = %target_status,
            "apply_mutation: task status transition"
        );
        task.status = target_status;

        // Keep meta counters consistent after any mutation.
        self.recount_meta();
        true
    }

    /// Apply multiple [`PlanMutation`]s to this [`TasksFile`] in memory.
    ///
    /// Returns the number of tasks actually changed.
    pub fn apply_mutations(&mut self, mutations: impl IntoIterator<Item = PlanMutation>) -> usize {
        mutations
            .into_iter()
            .filter(|m| self.apply_mutation(m.clone()))
            .count()
    }

    /// Recompute `[meta]` counters (`total`, `done`, `status`) from current tasks.
    ///
    /// Call this after any in-memory status change to keep the file consistent.
    pub fn recount_meta(&mut self) {
        self.meta.total = self.tasks.len() as u32;
        self.meta.done = self
            .tasks
            .iter()
            .filter(|t| t.status.eq_ignore_ascii_case("done"))
            .count() as u32;
        self.meta.status = if self.meta.total > 0 && self.meta.done == self.meta.total {
            "complete".to_string()
        } else {
            "ready".to_string()
        };
    }

    /// Atomically write this [`TasksFile`] to `path` using a tmp-then-rename
    /// strategy so a crash mid-write does not corrupt the plan file.
    pub fn write(&self, path: &Path) -> Result<()> {
        let serialized = toml::to_string_pretty(self).context("serialize TasksFile to TOML")?;

        let parent = path
            .parent()
            .with_context(|| format!("no parent directory for {}", path.display()))?;

        // Write to a sibling tmp file, then rename for crash safety.
        let tmp_path = parent.join(".tasks.toml.tmp");
        {
            let mut f = fs::File::create(&tmp_path)
                .with_context(|| format!("create tmp file {}", tmp_path.display()))?;
            f.write_all(serialized.as_bytes())
                .with_context(|| format!("write tmp file {}", tmp_path.display()))?;
            f.flush()
                .with_context(|| format!("flush tmp file {}", tmp_path.display()))?;
        }
        fs::rename(&tmp_path, path)
            .with_context(|| format!("rename {} -> {}", tmp_path.display(), path.display()))?;
        Ok(())
    }
}

fn validate_modern_fields_content(content: &str) -> Result<Vec<ModernFieldIssue>> {
    let raw: toml::Value = toml::from_str(content).context("parse tasks.toml")?;
    let Some(tasks) = raw.get("task").and_then(toml::Value::as_array) else {
        return Ok(vec![ModernFieldIssue {
            task_id: "tasks.toml".into(),
            missing_fields: vec!["task"],
        }]);
    };

    let mut issues = Vec::new();
    for (index, task) in tasks.iter().enumerate() {
        let task_table = task.as_table();
        let task_id = task_table
            .and_then(|table| table.get("id"))
            .and_then(toml::Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .map(|id| id.to_string())
            .unwrap_or_else(|| format!("task #{}", index + 1));

        let Some(table) = task_table else {
            issues.push(ModernFieldIssue {
                task_id,
                missing_fields: vec!["tier", "read_files", "verify", "depends_on"],
            });
            continue;
        };

        let mut missing_fields = Vec::new();

        let tier_missing = table
            .get("tier")
            .and_then(toml::Value::as_str)
            .is_none_or(|tier| tier.trim().is_empty());
        if tier_missing {
            missing_fields.push("tier");
        }

        let read_files_missing = table
            .get("context")
            .and_then(toml::Value::as_table)
            .and_then(|context| context.get("read_files"))
            .is_none();
        if read_files_missing {
            missing_fields.push("read_files");
        }

        if !table.contains_key("verify") {
            missing_fields.push("verify");
        }

        if !table.contains_key("depends_on") {
            missing_fields.push("depends_on");
        }

        if !missing_fields.is_empty() {
            issues.push(ModernFieldIssue {
                task_id,
                missing_fields,
            });
        }
    }

    Ok(issues)
}

fn extract_toml_payload(content: &str) -> String {
    let trimmed = content.trim();
    let Some(open_start) = trimmed.find("```") else {
        return trimmed.to_string();
    };
    let after_open = &trimmed[open_start + 3..];
    let Some(open_end) = after_open.find('\n') else {
        return trimmed.to_string();
    };
    let body = &after_open[open_end + 1..];
    if let Some(close_start) = body.rfind("```") {
        body[..close_start].trim().to_string()
    } else {
        body.trim().to_string()
    }
}

/// Deterministic TOML repair pipeline.
pub fn repair_toml(raw: &str) -> String {
    let t0 = std::time::Instant::now();
    let mut s = extract_toml_payload(raw);
    if toml::from_str::<toml::Value>(&s).is_ok() {
        return s;
    }

    // Strip embedded code blocks and obvious non-TOML lines (e.g. Rust code
    // that the agent dumped inside a ```toml fence).
    s = strip_embedded_code(&s);
    if toml::from_str::<toml::Value>(&s).is_ok() {
        let elapsed_us = t0.elapsed().as_micros();
        tracing::info!(elapsed_us, "repair_toml: fixed by stripping embedded code");
        return s;
    }

    // Strip trailing prose after last ]] or last key=value line. The fallback
    // checks both `]]` (end of array-of-tables entry) and prose patterns.
    s = strip_trailing_prose(&s);
    if toml::from_str::<toml::Value>(&s).is_ok() {
        let elapsed_us = t0.elapsed().as_micros();
        tracing::info!(elapsed_us, "repair_toml: fixed by stripping trailing prose");
        return s;
    }

    s = split_merged_fields(&s);
    s = close_unclosed_strings(&s);

    let elapsed_us = t0.elapsed().as_micros();
    if s != extract_toml_payload(raw) {
        tracing::info!(elapsed_us, "repair_toml: applied deterministic fixes");
    }
    s
}

/// Fix the common LLM mistake of using `name = "<slug>"` instead of
/// `plan = "<slug>"` in the `[meta]` section.
///
/// Called by the validation layer after `repair_toml`, because `name =` is
/// syntactically valid TOML (so `repair_toml` leaves it unchanged) but is
/// semantically wrong for plan generation output.
pub fn fix_meta_name_to_plan(s: &str) -> String {
    fix_meta_name_field(s)
}

fn fix_meta_name_field(s: &str) -> String {
    // Only apply inside the [meta] section: between `[meta]` and the next
    // top-level section header (a line starting with `[`).
    let Some(meta_pos) = s.find("[meta]") else {
        return s.to_string();
    };
    // Find the next section header after [meta].
    let after_meta = &s[meta_pos + 6..]; // skip "[meta]"
    let next_section = after_meta
        .find("\n[")
        .map(|i| meta_pos + 6 + i + 1)
        .unwrap_or(s.len());
    let meta_section = &s[meta_pos..next_section];

    // If the meta section already has `plan =`, nothing to do.
    if meta_section.contains("\nplan =") || meta_section.contains("\nplan=") {
        return s.to_string();
    }

    // Replace the first `name = ` occurrence inside the meta block.
    let fixed_meta = meta_section.replacen("name = ", "plan = ", 1);
    if fixed_meta == meta_section {
        return s.to_string();
    }

    format!("{}{}{}", &s[..meta_pos], fixed_meta, &s[next_section..])
}

/// Strip trailing non-TOML prose that follows the last recognizable TOML
/// content. Works on both `]]` (end of array-of-tables) and plain key=value
/// endings, stopping at lines that look like markdown/explanation text.
fn strip_trailing_prose(s: &str) -> String {
    // Walk backwards: find the last line that looks like TOML.
    let lines: Vec<&str> = s.lines().collect();
    let mut last_toml_line = 0usize;
    let mut in_multiline = false;

    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Track multi-line strings.
        if in_multiline {
            if trimmed.contains("\"\"\"") || trimmed.contains("'''") {
                in_multiline = false;
            }
            last_toml_line = i;
            continue;
        }
        if (trimmed.contains("= \"\"\"") || trimmed.contains("= '''"))
            && !trimmed.ends_with("\"\"\"")
            && !trimmed.ends_with("'''")
        {
            in_multiline = true;
            last_toml_line = i;
            continue;
        }
        // Lines that are clearly TOML.
        if trimmed.starts_with('[')   // section header or array
            || trimmed.contains('=')  // key = value
            || trimmed.starts_with('#')
        // comment
        {
            last_toml_line = i;
            continue;
        }
        // Lines that are clearly prose — stop here.
        if trimmed.starts_with("Note")
            || trimmed.starts_with("This")
            || trimmed.starts_with("The ")
            || trimmed.starts_with("You ")
            || trimmed.starts_with("Please")
        {
            break;
        }
    }

    lines[..=last_toml_line].join("\n")
}

fn split_merged_fields(s: &str) -> String {
    let field_boundaries = [
        "max_loc",
        "timeout_secs",
        "max_retries",
        "model_hint",
        "allowed_tools",
        "denied_tools",
        "depends_on",
        "status",
        "tier",
        "role",
        "verify",
        "files",
        "description",
        "title",
        "id",
    ];
    let mut result = s.to_string();
    for field in &field_boundaries {
        let pattern = format!("{field} = ");
        let merged = format!("\"{pattern}");
        let split = format!("\"\n{pattern}");
        result = result.replace(&merged, &split);
    }
    result
}

fn close_unclosed_strings(s: &str) -> String {
    let mut out = Vec::new();
    let mut in_multiline = false;
    let mut ml_delim: &str = "";

    for line in s.lines() {
        let trimmed = line.trim_start();

        // Skip TOML comments entirely.
        if trimmed.starts_with('#') {
            out.push(line.to_string());
            continue;
        }

        // Track multi-line string state so we don't miscount quotes inside them.
        if in_multiline {
            out.push(line.to_string());
            if trimmed.contains(ml_delim) {
                in_multiline = false;
            }
            continue;
        }

        // Detect opening of a multi-line TOML string on an assignment line.
        for delim in &["\"\"\"", "'''"] {
            if let Some(pos) = line.find(&format!("= {delim}")) {
                let after = &line[pos + 2 + delim.len()..];
                // Only multi-line if the closing delimiter doesn't appear on
                // the same line after the opening one.
                if !after.contains(delim) {
                    in_multiline = true;
                    ml_delim = delim;
                    break;
                }
            }
        }
        if in_multiline {
            out.push(line.to_string());
            continue;
        }

        // Count unescaped double-quotes outside of triple-quote sequences.
        // A simple parity check: odd count means an unclosed string.
        let quote_count = line.chars().filter(|&c| c == '"').count();
        if quote_count % 2 != 0 {
            out.push(format!("{line}\""));
        } else {
            out.push(line.to_string());
        }
    }

    out.join("\n")
}

/// Strip nested fenced code blocks and obvious non-TOML lines (Rust keywords,
/// `//` comments) from content that should be pure TOML.  Lines inside TOML
/// multi-line literal strings (`'''`) or multi-line basic strings (`"""`) are
/// left intact so we do not corrupt real string values.
fn strip_embedded_code(input: &str) -> String {
    // Rust (and other language) keywords that never start a valid TOML line.
    const CODE_PREFIXES: &[&str] = &[
        "pub ", "fn ", "use ", "impl ", "struct ", "enum ", "mod ", "let ", "const ", "static ",
        "trait ", "type ",
    ];

    let mut out = Vec::new();
    let mut in_fenced_block = false;
    let mut in_multiline_string = false;
    let mut multiline_delim: &str = "";

    for line in input.lines() {
        let trimmed = line.trim();

        // Track TOML multi-line strings (""" or ''').
        if !in_fenced_block {
            if in_multiline_string {
                out.push(line);
                if trimmed.ends_with(multiline_delim)
                    || trimmed.contains(multiline_delim) && !trimmed.starts_with(multiline_delim)
                {
                    in_multiline_string = false;
                }
                continue;
            }

            // Detect multi-line string opening on an assignment line.
            if (trimmed.contains("= \"\"\"") || trimmed.contains("= '''")) && !in_multiline_string {
                out.push(line);
                // Check whether the closing delimiter is on the same line
                // (after the opening one).
                let after_eq = if let Some(pos) = trimmed.find("= \"\"\"") {
                    &trimmed[pos + 5..]
                } else if let Some(pos) = trimmed.find("= '''") {
                    &trimmed[pos + 5..]
                } else {
                    ""
                };
                let delim = if trimmed.contains("= \"\"\"") {
                    "\"\"\""
                } else {
                    "'''"
                };
                if !after_eq.contains(delim) {
                    in_multiline_string = true;
                    multiline_delim = delim;
                }
                continue;
            }
        }

        // Detect nested fenced code blocks (```rust, ```python, etc.).
        if trimmed.starts_with("```") {
            if in_fenced_block {
                // Closing fence — drop it.
                in_fenced_block = false;
            } else {
                // Opening fence — start dropping.
                in_fenced_block = true;
            }
            continue;
        }

        if in_fenced_block {
            // Inside a nested code block — drop the line.
            continue;
        }

        // Drop Rust-style line comments that are not TOML comments.
        if trimmed.starts_with("//") {
            continue;
        }

        // Drop lines that start with a Rust keyword.
        if CODE_PREFIXES.iter().any(|p| trimmed.starts_with(p)) {
            continue;
        }

        // Drop standalone curly-brace lines (struct/impl bodies) that are not
        // TOML inline tables. A bare `{` or `}` on its own line is never valid
        // TOML outside of a multi-line string.
        if trimmed == "{" || trimmed == "}" {
            continue;
        }

        // Drop Rust field-like lines:  `field_name: Type,`
        if trimmed.ends_with(',')
            && trimmed.contains(": ")
            && !trimmed.contains('=')
            && !trimmed.starts_with('[')
            && !trimmed.starts_with('#')
        {
            continue;
        }

        out.push(line);
    }

    out.join("\n")
}

// ─── Tests ─────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// 9134: `workspace` parses on a task and defaults to `git_worktree`; a
    /// `[profiles.<domain>]` default applies to a task that names none; and
    /// plan validation refuses a `scratch_dir` task that names no data in
    /// `files`.
    #[test]
    fn task_workspace_kind_parses_scratch_dir() {
        let tasks = TasksFile::parse_str(
            r#"[meta]
plan = "data"

[[task]]
id = "T1"
title = "Clean the export"
role = "researcher"
workspace = "scratch_dir"
files = ["data/export.csv"]

[[task]]
id = "T2"
title = "Summarize it"
role = "researcher"
domain = "data"
"#,
        )
        .expect("parse");
        let config = RokoConfig::default();
        assert_eq!(
            tasks.tasks[0].hints.workspace,
            Some(WorkspaceKind::ScratchDir)
        );
        assert_eq!(
            tasks.tasks[0].workspace_kind(&config),
            WorkspaceKind::ScratchDir
        );
        assert_eq!(
            tasks.tasks[1].workspace_kind(&config),
            WorkspaceKind::GitWorktree
        );
        let written = toml::to_string(&tasks).expect("write tasks.toml");
        assert!(written.contains("workspace = \"scratch_dir\""), "{written}");

        let mut data = RokoConfig::default();
        let profile = roko_core::config::schema::DomainProfile {
            name: "data".to_string(),
            workspace: Some(WorkspaceKind::ScratchDir),
            ..Default::default()
        };
        data.profiles.insert("data".to_string(), profile);
        assert_eq!(
            tasks.tasks[1].workspace_kind(&data),
            WorkspaceKind::ScratchDir
        );

        let workspace = tempfile::tempdir().expect("tempdir");
        let plan_dir = workspace.path().join("plans").join("data");
        std::fs::create_dir_all(&plan_dir).expect("plan directory");
        let unnamed = "[meta]\nplan = \"data\"\n\n[[task]]\nid = \"T1\"\ntitle = \"Clean\"\n\
                       role = \"researcher\"\nworkspace = \"scratch_dir\"\n";
        std::fs::write(plan_dir.join("tasks.toml"), unnamed).expect("tasks.toml");
        let report = crate::plan_validate::validate_plans_dir_with_workdir(
            &plan_dir,
            None,
            Some(workspace.path()),
        )
        .expect("validate");
        let found: Vec<&str> = report
            .plans
            .iter()
            .flat_map(|plan| &plan.diagnostics)
            .map(|diagnostic| diagnostic.rule_id.as_str())
            .collect();
        assert!(found.contains(&"PLAN_048"), "{found:?}");
    }

    #[test]
    fn parse_minimal_tasks_toml() {
        let toml = r#"
[meta]
plan = "test"
total = 2

[[task]]
id = "T1"
title = "Do thing"
status = "ready"
depends_on = []

[[task]]
id = "T2"
title = "Do other thing"
status = "ready"
depends_on = ["T1"]
"#;
        let parsed: TasksFile = toml::from_str(toml).unwrap();
        assert_eq!(parsed.meta.plan, "test");
        assert_eq!(parsed.tasks.len(), 2);
        assert_eq!(parsed.tasks[1].depends_on, vec!["T1"]);
        assert_eq!(parsed.tasks[0].max_retries, 3);
    }

    #[test]
    fn parse_agent_output_strips_fences() {
        let output = r#"
Here is the plan:
```toml
[meta]
plan = "test"
total = 1

[[task]]
id = "T1"
title = "Split work"
status = "ready"
depends_on = []
```
"#;
        let parsed = TasksFile::parse_agent_output(output).unwrap();
        assert_eq!(parsed.meta.plan, "test");
        assert_eq!(parsed.tasks.len(), 1);
        assert_eq!(parsed.tasks[0].id, "T1");
    }

    #[test]
    fn parse_full_task_with_context() {
        let toml = r#"
[meta]
plan = "test"
total = 1

[[task]]
id = "T1"
title = "Wire module"
role = "researcher"
tier = "focused"
frequency = "delta"
model_hint = "claude-sonnet-4-6"
replan_strategy = "decompose"
max_loc = 50
max_retries = 5
write_files = ["src/main.rs"]
allowed_tools = ["read_file", "grep"]
mcp_servers = ["filesystem", "git"]
depends_on = []

[task.context]
read_files = [
    { path = "src/lib.rs", lines = "40-80", why = "API surface" },
]
symbols = ["SystemPromptBuilder::new"]
anti_patterns = ["Do NOT create new files"]

[[task.verify]]
phase = "structural"
command = "grep -q SystemPromptBuilder src/main.rs"
fail_msg = "Import not found"

[[task.verify]]
phase = "compile"
command = "cargo check -p roko-cli"
"#;
        let parsed: TasksFile = toml::from_str(toml).unwrap();
        let task = &parsed.tasks[0];
        assert_eq!(task.tier, "focused");
        assert_eq!(task.frequency, Some(OperatingFrequency::Delta));
        assert_eq!(task.model_hint.as_deref(), Some("claude-sonnet-4-6"));
        assert_eq!(task.replan_strategy, Some(ReplanStrategy::Decompose));
        assert_eq!(task.max_loc, Some(50));
        assert_eq!(task.files, vec!["src/main.rs"]);
        assert_eq!(
            task.allowed_tools,
            Some(vec!["read_file".into(), "grep".into()])
        );
        assert_eq!(
            task.mcp_servers,
            Some(vec!["filesystem".into(), "git".into()])
        );
        assert_eq!(task.max_retries, 5);
        let expected_denied: Vec<String> = denied_tools_for_role("researcher")
            .unwrap()
            .iter()
            .map(|tool| (*tool).to_string())
            .collect();
        assert_eq!(task.denied_tools, Some(expected_denied));
        assert_eq!(task.timeout_secs, 0);
        assert!(task.context.is_some());
        let ctx = task.context.as_ref().unwrap();
        assert_eq!(ctx.read_files.len(), 1);
        assert_eq!(ctx.read_files[0].lines.as_deref(), Some("40-80"));
        assert_eq!(ctx.anti_patterns.len(), 1);
        assert_eq!(task.verify.len(), 2);
        assert_eq!(task.verify[0].timeout_ms, 900_000);
        let rendered = toml::to_string(&parsed).unwrap();
        assert!(rendered.contains("frequency = \"delta\""));
        assert!(rendered.contains("replan_strategy = \"decompose\""));
    }

    /// gap-0f3980: every field of `roko_core::Task` parses from `tasks.toml`
    /// into `TaskDef`, as its own field or a hint, and survives the JSON a
    /// Graph node carries. The `Task` literal lists every field, so a field
    /// added to `Task` breaks this test until it is set here, and then fails
    /// it until `TaskDef` or `TaskHints` reads it.
    #[test]
    fn parses_every_task_routing_field() {
        use roko_core::task::{
            Task, TaskCategory, TaskComplexityBand, TaskContextWeight, TaskQualityProfile,
            TaskReasoningLevel, TaskSpeedPriority, TaskStatus,
        };

        let strings = |values: &[&str]| -> Option<Vec<String>> {
            Some(values.iter().map(|value| (*value).to_string()).collect())
        };
        let authored = Task {
            id: "T01".into(),
            title: "Check the parser".into(),
            status: TaskStatus::Pending,
            files: vec!["crates/roko-cli/src/task_parser.rs".into()],
            role: Some("implementer".into()),
            acceptance: vec!["every hint parses".into()],
            depends_on: vec![],
            parallel_group: Some("parsers".into()),
            exclusive_files: false,
            estimated_minutes: Some(15),
            types_to_define: strings(&["pub struct TaskHints"]),
            formulas: strings(&["retries = 2 * (k + 1) - 1"]),
            test_invariants: strings(&["INV-7"]),
            imports: strings(&["roko_core::TaskHints"]),
            example_pattern: Some("crates/roko-core/src/task.rs".into()),
            context_files: strings(&["crates/roko-core/src/task.rs"]),
            plan_section: Some("## Parsing".into()),
            skills: strings(&["serde"]),
            category: Some(TaskCategory::Verification),
            reasoning_level: Some(TaskReasoningLevel::High),
            speed_priority: Some(TaskSpeedPriority::Accuracy),
            quality_profile: Some(TaskQualityProfile::Hardened),
            context_weight: Some(TaskContextWeight::Deep),
            research_before_edit: Some(true),
            tags: strings(&["parser"]),
            dependency_tags: strings(&["serde"]),
            fixture_keys: strings(&["plans"]),
            sidecar_requirements: strings(&["none"]),
            integration_surfaces: strings(&["plan run"]),
            complexity_band: Some(TaskComplexityBand::Complex),
            preferred_model: Some("claude-opus-4-1".into()),
            preferred_provider: Some("anthropic".into()),
            escalate_on_retry: Some(true),
            domain: Some(TaskDomain::Code),
        };
        let authored_json = serde_json::to_value(&authored).expect("serialize Task");
        let authored_fields = authored_json.as_object().expect("a Task is an object");
        assert!(
            authored_fields.values().all(|value| !value.is_null()),
            "set every Task field: {authored_json}"
        );

        let task_table = toml::to_string(&authored).expect("Task as TOML");
        let content = format!("[meta]\nplan = \"hints\"\n\n[[task]]\n{task_table}");
        let file = TasksFile::parse_str(&content).expect("parse every Task field");
        let parsed = file.tasks[0].clone();
        let parsed_json = serde_json::to_value(&parsed).expect("serialize TaskDef");
        for (key, value) in authored_fields {
            assert_eq!(parsed_json.get(key), Some(value), "Task field `{key}`");
        }
        assert_eq!(parsed.hints.category, Some(TaskCategory::Verification));
        assert_eq!(parsed.hints.exclusive_files, Some(false));
        // A rewritten tasks.toml (plan regeneration) keeps them too.
        let rewritten = toml::to_string(&file).expect("write tasks.toml");
        let from_toml = TasksFile::parse_str(&rewritten).expect("read the rewrite");
        assert_eq!(from_toml.tasks[0].hints, parsed.hints);

        // `context_files` join the files to read, once, however often the
        // task is serialized and read back.
        let read_files = |task: &TaskDef| -> Vec<(String, String)> {
            let context = task.context.as_ref().expect("context");
            context
                .read_files
                .iter()
                .map(|file| (file.path.clone(), file.why.clone()))
                .collect()
        };
        let expected = vec![(
            "crates/roko-core/src/task.rs".to_string(),
            "context".to_string(),
        )];
        assert_eq!(read_files(&parsed), expected);
        let reread: TaskDef = serde_json::from_value(parsed_json.clone()).expect("read back");
        assert_eq!(read_files(&reread), expected);
        assert_eq!(serde_json::to_value(&reread).unwrap(), parsed_json);

        // A task without hints parses as before and serializes no hint keys.
        let plain = TasksFile::parse_str(
            "[meta]\nplan = \"hints\"\n\n[[task]]\nid = \"T02\"\ntitle = \"Plain\"\n",
        )
        .expect("parse a plain task")
        .tasks
        .remove(0);
        assert_eq!(plain.hints, TaskHints::default());
        assert!(plain.context.is_none());
        assert_eq!(
            serde_json::to_value(TaskHints::default()).unwrap(),
            serde_json::json!({})
        );
    }

    /// gap-0f3980: the specification hints become a prompt section, and a
    /// task without them gets none.
    #[test]
    fn specification_hints_reach_the_task_prompt() {
        let task = TasksFile::parse_str(
            r#"
[meta]
plan = "hints"

[[task]]
id = "T1"
title = "Add the hint struct"
types_to_define = ["pub struct TaskHints"]
example_pattern = "crates/roko-core/src/task.rs"
test_invariants = ["an empty task sets no hint"]
"#,
        )
        .expect("parse")
        .tasks
        .remove(0);
        // The prompt builder appends this section to the task's prompt.
        let section = task.specification_section();
        assert!(
            section.contains(
                "\n## Specification\n### Types to Define\n- pub struct TaskHints\n\n\
                 ### Example Pattern\ncrates/roko-core/src/task.rs\n\n\
                 ### Test Invariants\n- an empty task sets no hint\n"
            ),
            "{section}"
        );
        assert!(!section.contains("### Formulas"), "{section}");

        let mut plain = task.clone();
        plain.hints = TaskHints::default();
        assert!(plain.specification_section().is_empty());
    }

    #[test]
    fn effective_model_by_tier() {
        let task = TaskDef {
            id: "T1".into(),
            title: "test".into(),
            description: Some("test task".into()),
            role: None,
            status: "ready".into(),
            tier: "mechanical".into(),
            frequency: None,
            model_hint: None,
            replan_strategy: None,
            max_loc: None,
            files: vec![],
            allowed_tools: None,
            denied_tools: None,
            mcp_servers: None,
            depends_on: vec![],
            depends_on_plan: vec![],
            split_into: None,
            context: None,
            verify: vec![],
            timeout_secs: 600,
            max_retries: 3,
            acceptance: vec![],
            acceptance_contract: None,
            accept: None,
            domain: None,
            estimated_minutes: None,
            crates_touched: None,
            sequence: 0,
            spec: Default::default(),
            hints: TaskHints::default(),
        };
        assert_eq!(task.effective_model("fallback", None), "claude-haiku-4-5");

        let t2 = TaskDef {
            tier: "architectural".into(),
            ..task.clone()
        };
        assert_eq!(t2.effective_model("fallback", None), "claude-opus-4-6");

        let t3 = TaskDef {
            tier: "focused".into(),
            model_hint: Some("custom-model".into()),
            replan_strategy: None,
            ..task.clone()
        };
        assert_eq!(t3.effective_model("fallback", None), "custom-model");

        // Aliases read through `TaskTier::parse`; an unknown tier falls back.
        let t4 = TaskDef {
            tier: "Fast".into(),
            ..task.clone()
        };
        assert_eq!(t4.effective_model("fallback", None), "claude-haiku-4-5");
        assert!(!t4.needs_external_context());
        let t5 = TaskDef {
            tier: "mechancial".into(),
            ..task
        };
        assert_eq!(t5.effective_model("fallback", None), "fallback");
        assert!(t2.needs_external_context());
    }

    #[test]
    fn operating_frequency_uses_explicit_frequency() {
        let task = TaskDef {
            id: "T1".into(),
            title: "test".into(),
            description: Some("test task".into()),
            role: None,
            status: "ready".into(),
            tier: "mechanical".into(),
            frequency: Some(OperatingFrequency::Gamma),
            model_hint: None,
            replan_strategy: None,
            max_loc: None,
            files: vec![],
            allowed_tools: None,
            denied_tools: None,
            mcp_servers: None,
            depends_on: vec![],
            depends_on_plan: vec![],
            split_into: None,
            context: None,
            verify: vec![],
            timeout_secs: 600,
            max_retries: 3,
            acceptance: vec![],
            acceptance_contract: None,
            accept: None,
            domain: None,
            estimated_minutes: None,
            crates_touched: None,
            sequence: 0,
            spec: Default::default(),
            hints: TaskHints::default(),
        };
        assert_eq!(task.operating_frequency(), OperatingFrequency::Gamma);
    }

    #[test]
    fn operating_frequency_infers_from_description() {
        let reactive = TaskDef {
            id: "T1".into(),
            title: "test".into(),
            description: Some("quick fix the typo in the rename flow".into()),
            role: None,
            status: "ready".into(),
            tier: "mechanical".into(),
            frequency: None,
            model_hint: None,
            replan_strategy: None,
            max_loc: None,
            files: vec![],
            allowed_tools: None,
            denied_tools: None,
            mcp_servers: None,
            depends_on: vec![],
            depends_on_plan: vec![],
            split_into: None,
            context: None,
            verify: vec![],
            timeout_secs: 600,
            max_retries: 3,
            acceptance: vec![],
            acceptance_contract: None,
            accept: None,
            domain: None,
            estimated_minutes: None,
            crates_touched: None,
            sequence: 0,
            spec: Default::default(),
            hints: TaskHints::default(),
        };
        assert_eq!(reactive.operating_frequency(), OperatingFrequency::Gamma);

        let reflective = TaskDef {
            id: "T2".into(),
            title: "plan".into(),
            description: Some("plan and design a consolidation pass".into()),
            role: None,
            status: "ready".into(),
            tier: "focused".into(),
            frequency: None,
            model_hint: None,
            replan_strategy: None,
            max_loc: None,
            files: vec![],
            allowed_tools: None,
            denied_tools: None,
            mcp_servers: None,
            depends_on: vec![],
            depends_on_plan: vec![],
            split_into: None,
            context: None,
            verify: vec![],
            timeout_secs: 600,
            max_retries: 3,
            acceptance: vec![],
            acceptance_contract: None,
            accept: None,
            domain: None,
            estimated_minutes: None,
            crates_touched: None,
            sequence: 0,
            spec: Default::default(),
            hints: TaskHints::default(),
        };
        assert_eq!(reflective.operating_frequency(), OperatingFrequency::Delta);

        let deliberative = TaskDef {
            id: "T3".into(),
            title: "implement".into(),
            description: Some("implement code change".into()),
            role: None,
            status: "ready".into(),
            tier: "architectural".into(),
            frequency: None,
            model_hint: None,
            replan_strategy: None,
            max_loc: None,
            files: vec![],
            allowed_tools: None,
            denied_tools: None,
            mcp_servers: None,
            depends_on: vec![],
            depends_on_plan: vec![],
            split_into: None,
            context: None,
            verify: vec![],
            timeout_secs: 600,
            max_retries: 3,
            acceptance: vec![],
            acceptance_contract: None,
            accept: None,
            domain: None,
            estimated_minutes: None,
            crates_touched: None,
            sequence: 0,
            spec: Default::default(),
            hints: TaskHints::default(),
        };
        assert_eq!(
            deliberative.operating_frequency(),
            OperatingFrequency::Theta
        );
    }

    #[test]
    fn ready_tasks_respects_deps() {
        let tasks: TasksFile = toml::from_str(
            r#"
[meta]
plan = "test"
total = 3

[[task]]
id = "T1"
title = "first"
depends_on = []

[[task]]
id = "T2"
title = "second"
depends_on = ["T1"]

[[task]]
id = "T3"
title = "independent"
depends_on = []
"#,
        )
        .unwrap();

        let ready = tasks.ready_tasks(&[]);
        assert_eq!(ready.len(), 2); // T1 and T3
        assert!(ready.iter().any(|t| t.id == "T1"));
        assert!(ready.iter().any(|t| t.id == "T3"));

        let ready2 = tasks.ready_tasks(&["T1".into()]);
        assert_eq!(ready2.len(), 3); // T1 (already done but still "ready" status), T2, T3
    }

    #[test]
    fn parallel_groups_computes_levels() {
        let tasks: TasksFile = toml::from_str(
            r#"
[meta]
plan = "test"
total = 4

[[task]]
id = "T1"
title = "first"
depends_on = []

[[task]]
id = "T2"
title = "also first"
depends_on = []

[[task]]
id = "T3"
title = "depends on T1"
depends_on = ["T1"]

[[task]]
id = "T4"
title = "depends on T3"
depends_on = ["T3"]
"#,
        )
        .unwrap();

        let groups = tasks.parallel_groups();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].len(), 2); // T1, T2 (parallel)
        assert_eq!(groups[1].len(), 1); // T3
        assert_eq!(groups[2].len(), 1); // T4
    }

    #[test]
    fn validate_structure_accepts_valid_plan() {
        let tasks: TasksFile = toml::from_str(
            r#"
[meta]
plan = "test"
total = 2

[[task]]
id = "T1"
title = "first"
description = "bootstrap"
depends_on = []

[[task]]
id = "T2"
title = "second"
description = "follow up"
depends_on = ["T1"]
"#,
        )
        .unwrap();

        assert!(tasks.validate_structure().is_empty());
    }

    #[test]
    fn validate_structure_reports_graph_problems() {
        let tasks: TasksFile = toml::from_str(
            r#"
[meta]
plan = "test"
total = 3

[[task]]
id = "T1"
title = "first"
description = "one"
depends_on = ["T2"]

[[task]]
id = "T2"
title = "second"
description = "two"
depends_on = ["T1"]

[[task]]
id = "T3"
title = "third"
description = "three"
depends_on = ["missing"]
"#,
        )
        .unwrap();

        let issues = tasks.validate_structure();
        assert!(
            issues
                .iter()
                .any(|issue| matches!(issue, TaskValidationIssue::UnknownDependency { .. }))
        );
        assert!(
            issues
                .iter()
                .any(|issue| matches!(issue, TaskValidationIssue::CircularDependency { .. }))
        );
        assert!(
            issues
                .iter()
                .any(|issue| matches!(issue, TaskValidationIssue::NoStartNode))
        );
    }

    #[test]
    fn validate_structure_accepts_valid_plan_dependencies() {
        let tasks: TasksFile = toml::from_str(
            r#"
[meta]
plan = "consumer-plan"
total = 1

[[task]]
id = "T1"
title = "consume upstream work"
description = "wait for upstream"
depends_on = []
depends_on_plan = ["upstream-core", "shared-utils"]
"#,
        )
        .unwrap();

        assert!(tasks.validate_structure().is_empty());
    }

    #[test]
    fn validate_structure_reports_invalid_plan_dependencies() {
        let tasks: TasksFile = toml::from_str(
            r#"
[meta]
plan = "consumer-plan"
total = 1

[[task]]
id = "T1"
title = "consume upstream work"
description = "wait for upstream"
depends_on = []
depends_on_plan = ["consumer-plan", "upstream:task"]
"#,
        )
        .unwrap();

        let issues = tasks.validate_structure();
        assert_eq!(issues.len(), 2);
        assert!(issues.iter().any(|issue| matches!(
            issue,
            TaskValidationIssue::UnknownDependency { dependency, .. }
                if dependency == "consumer-plan"
        )));
        assert!(issues.iter().any(|issue| matches!(
            issue,
            TaskValidationIssue::UnknownDependency { dependency, .. }
                if dependency == "upstream:task"
        )));
    }

    #[test]
    fn validate_structure_reports_missing_description() {
        let tasks: TasksFile = toml::from_str(
            r#"
[meta]
plan = "test"
total = 1

[[task]]
id = "T1"
title = "first"
depends_on = []
"#,
        )
        .unwrap();

        let issues = tasks.validate_structure();
        assert!(issues.iter().any(|issue| matches!(
            issue,
            TaskValidationIssue::MissingRequiredField {
                field: "description",
                ..
            }
        )));
    }

    #[test]
    fn duplicate_task_ids_produce_validation_error() {
        let tasks: TasksFile = toml::from_str(
            r#"
[meta]
plan = "test"
total = 2

[[task]]
id = "T1"
title = "first"
description = "first task"
depends_on = []

[[task]]
id = "T1"
title = "duplicate"
description = "also T1"
depends_on = []
"#,
        )
        .unwrap();

        let issues = tasks.validate_structure();
        assert!(
            issues
                .iter()
                .any(|issue| matches!(issue, TaskValidationIssue::DuplicateId(id) if id == "T1"))
        );
    }

    #[test]
    fn quality_warnings_report_missing_context_and_verify() {
        let tasks: TasksFile = toml::from_str(
            r#"
[meta]
plan = "test"
total = 1

[[task]]
id = "T1"
title = "first"
description = "small task"
depends_on = []
"#,
        )
        .unwrap();

        let warnings = tasks.quality_warnings();
        assert!(warnings.iter().any(|warning| matches!(
            warning,
            TaskQualityWarning::MissingReadFiles { task_id } if task_id == "T1"
        )));
        assert!(warnings.iter().any(|warning| matches!(
            warning,
            TaskQualityWarning::MissingVerify { task_id } if task_id == "T1"
        )));
    }

    #[test]
    fn quality_warnings_report_long_description_and_task_count() {
        let long_description = std::iter::repeat("word")
            .take(501)
            .collect::<Vec<_>>()
            .join(" ");

        let mut tasks = TasksFile {
            meta: TaskMeta {
                plan: "test".into(),
                title: None,
                iteration: 0,
                total: 21,
                done: 0,
                status: "ready".into(),
                superseded_by: None,
                max_parallel: Some(1),
                estimated_total_minutes: 0,
                skip_enrichment: false,
                failure_policy: None,
                workspace_rungs: None,
                verify: Vec::new(),
                cold_verify: false,
                approval: None,
                allow_unverified: false,
                outbound: None,
                dropped_checks: Vec::new(),
                sources: Vec::new(),
            },
            tasks: Vec::new(),
        };

        for idx in 0..21 {
            tasks.tasks.push(TaskDef {
                id: format!("T{}", idx + 1),
                title: "task".into(),
                description: if idx == 0 {
                    Some(long_description.clone())
                } else {
                    Some("small task".into())
                },
                role: None,
                status: "ready".into(),
                tier: "focused".into(),
                frequency: None,
                model_hint: None,
                replan_strategy: None,
                max_loc: None,
                files: vec![],
                allowed_tools: None,
                denied_tools: None,
                mcp_servers: None,
                depends_on: vec![],
                depends_on_plan: vec![],
                split_into: None,
                context: Some(TaskContext {
                    read_files: vec![ReadFile {
                        path: "src/lib.rs".into(),
                        lines: Some("1-10".into()),
                        why: "context".into(),
                    }],
                    symbols: vec![],
                    anti_patterns: vec![],
                    prior_failures: vec![],
                    impact_acknowledgement: None,
                }),
                verify: vec![VerifyStep {
                    phase: "compile".into(),
                    command: "cargo check".into(),
                    fail_msg: None,
                    timeout_ms: 60_000,
                    scope: Vec::new(),
                    covers: Vec::new(),
                    expect: None,
                }],
                timeout_secs: 600,
                max_retries: 3,
                acceptance: vec![],
                acceptance_contract: None,
                accept: None,
                domain: None,
                estimated_minutes: None,
                crates_touched: None,
                sequence: 0,
                spec: Default::default(),
                hints: TaskHints::default(),
            });
        }

        let warnings = tasks.quality_warnings();
        assert!(warnings.iter().any(|warning| matches!(
            warning,
            TaskQualityWarning::TooManyTasks { task_count } if *task_count == 21
        )));
        assert!(warnings.iter().any(|warning| matches!(
            warning,
            TaskQualityWarning::LongDescription { task_id, word_count }
                if task_id == "T1" && *word_count == 501
        )));
    }

    #[test]
    fn update_cross_refs() {
        let mut tasks: TasksFile = toml::from_str(
            r#"
[meta]
plan = "test"
total = 1

[[task]]
id = "T1"
title = "depends on external"
depends_on = ["other-plan:T3"]
"#,
        )
        .unwrap();
        tasks.update_cross_refs("other-plan:T3", "other-plan:T5");
        assert_eq!(tasks.tasks[0].depends_on[0], "other-plan:T5");
    }

    #[test]
    fn explicit_denied_tools_override_role_defaults() {
        let toml = r#"
[meta]
plan = "test"
total = 1

[[task]]
id = "R1"
title = "Research"
role = "researcher"
denied_tools = ["custom_block"]
depends_on = []
"#;
        let parsed: TasksFile = toml::from_str(toml).unwrap();
        let task = &parsed.tasks[0];
        assert_eq!(task.role.as_deref(), Some("researcher"));
        assert_eq!(task.denied_tools, Some(vec!["custom_block".into()]));
    }

    #[test]
    fn validate_modern_fields_reports_missing_keys() {
        let content = r#"
[meta]
plan = "demo"
iteration = 1
total = 1
done = 0
status = "ready"

[[task]]
id = "T1"
title = "Legacy task"
status = "ready"
depends_on = []
"#;
        let issues = validate_modern_fields_content(content).unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(
            issues[0].missing_fields,
            vec!["tier", "read_files", "verify"]
        );
    }

    /// A modern task names no model: role and tier route it (bug-a5cd6b).
    #[test]
    fn validate_modern_fields_accepts_full_metadata() {
        let content = r#"
[meta]
plan = "demo"
iteration = 1
total = 1
done = 0
status = "ready"

[[task]]
id = "T1"
title = "Modern task"
status = "ready"
tier = "focused"
depends_on = []
verify = [{ phase = "compile", command = "cargo check" }]

[task.context]
read_files = [{ path = "src/lib.rs" }]
"#;
        let issues = validate_modern_fields_content(content).unwrap();
        assert!(issues.is_empty());
    }

    #[test]
    fn apply_role_tool_defaults_reviewer_denies_write_tools() {
        let toml = r#"
[meta]
plan = "test"
total = 1

[[task]]
id = "T1"
title = "Review code"
role = "reviewer"
depends_on = []
"#;
        let parsed: TasksFile = toml::from_str(toml).unwrap();
        let task = &parsed.tasks[0];
        let denied = task
            .denied_tools
            .as_ref()
            .expect("reviewer should have denied_tools");
        assert!(denied.contains(&"write_file".to_string()));
        assert!(denied.contains(&"edit_file".to_string()));
        assert!(!denied.contains(&"bash".to_string()));
    }

    #[test]
    fn apply_role_tool_defaults_strategist_denies_destructive_tools() {
        let toml = r#"
[meta]
plan = "test"
total = 1

[[task]]
id = "T1"
title = "Plan work"
role = "strategist"
depends_on = []
"#;
        let parsed: TasksFile = toml::from_str(toml).unwrap();
        let task = &parsed.tasks[0];
        let denied = task
            .denied_tools
            .as_ref()
            .expect("strategist should have denied_tools");
        assert!(denied.contains(&"write_file".to_string()));
        assert!(denied.contains(&"edit_file".to_string()));
        assert!(denied.contains(&"bash".to_string()));
        assert!(denied.contains(&"run_tests".to_string()));
    }

    #[test]
    fn apply_role_tool_defaults_scribe_denies_exec_tools() {
        let toml = r#"
[meta]
plan = "test"
total = 1

[[task]]
id = "T1"
title = "Write docs"
role = "scribe"
depends_on = []
"#;
        let parsed: TasksFile = toml::from_str(toml).unwrap();
        let task = &parsed.tasks[0];
        let denied = task
            .denied_tools
            .as_ref()
            .expect("scribe should have denied_tools");
        assert!(denied.contains(&"bash".to_string()));
        assert!(denied.contains(&"run_tests".to_string()));
        // Scribe CAN write files.
        assert!(!denied.contains(&"write_file".to_string()));
        assert!(!denied.contains(&"edit_file".to_string()));
    }

    #[test]
    fn apply_role_tool_defaults_implementer_has_no_denials() {
        let toml = r#"
[meta]
plan = "test"
total = 1

[[task]]
id = "T1"
title = "Write code"
role = "implementer"
depends_on = []
"#;
        let parsed: TasksFile = toml::from_str(toml).unwrap();
        let task = &parsed.tasks[0];
        assert!(
            task.denied_tools.is_none(),
            "implementer should have no denied tools"
        );
    }

    #[test]
    fn apply_role_tool_defaults_auditor_gets_reviewer_profile() {
        let toml = r#"
[meta]
plan = "test"
total = 1

[[task]]
id = "T1"
title = "Audit code"
role = "auditor"
depends_on = []
"#;
        let parsed: TasksFile = toml::from_str(toml).unwrap();
        let task = &parsed.tasks[0];
        let denied = task
            .denied_tools
            .as_ref()
            .expect("auditor should have denied_tools");
        assert!(denied.contains(&"write_file".to_string()));
        assert!(denied.contains(&"edit_file".to_string()));
    }

    #[test]
    fn max_loc_zero_normalizes_to_none() {
        let toml = r#"
[meta]
plan = "test"
total = 1

[[task]]
id = "T1"
title = "Task with zero max_loc"
status = "ready"
depends_on = []
max_loc = 0
"#;
        let parsed: TasksFile = toml::from_str(toml).unwrap();
        assert_eq!(
            parsed.tasks[0].max_loc, None,
            "max_loc=0 should normalize to None"
        );
    }

    #[test]
    fn max_loc_positive_preserved() {
        let toml = r#"
[meta]
plan = "test"
total = 1

[[task]]
id = "T1"
title = "Task with positive max_loc"
status = "ready"
depends_on = []
max_loc = 500
"#;
        let parsed: TasksFile = toml::from_str(toml).unwrap();
        assert_eq!(parsed.tasks[0].max_loc, Some(500));
    }

    #[test]
    fn max_loc_missing_is_none() {
        let toml = r#"
[meta]
plan = "test"
total = 1

[[task]]
id = "T1"
title = "Task without max_loc"
status = "ready"
depends_on = []
"#;
        let parsed: TasksFile = toml::from_str(toml).unwrap();
        assert_eq!(parsed.tasks[0].max_loc, None);
    }

    #[test]
    fn validation_does_not_reject_max_loc_zero() {
        let toml = r#"
[meta]
plan = "test"
total = 1

[[task]]
id = "T1"
title = "Task with zero max_loc"
status = "ready"
depends_on = []
max_loc = 0
"#;
        let parsed: TasksFile = toml::from_str(toml).unwrap();
        let issues = parsed.validate_against_schema();
        let max_loc_issues: Vec<_> = issues.iter().filter(|i| i.contains("max_loc")).collect();
        assert!(
            max_loc_issues.is_empty(),
            "max_loc=0 should not produce validation errors"
        );
    }

    #[test]
    fn schema_validation_reads_tiers_through_task_tier() {
        let toml = r#"
[meta]
plan = "test"

[[task]]
id = "T1"
title = "an alias with padding"
role = "researcher"
tier = " T0 "

[[task]]
id = "T2"
title = "an alias in capitals"
role = "researcher"
tier = "Premium"

[[task]]
id = "T3"
title = "a typo"
role = "researcher"
tier = "mechancial"
"#;
        let parsed: TasksFile = toml::from_str(toml).unwrap();
        let tier_issues: Vec<String> = parsed
            .validate_against_schema()
            .into_iter()
            .filter(|issue| issue.contains("tier"))
            .collect();
        assert_eq!(
            tier_issues,
            [
                "T3: unknown tier 'mechancial' (valid: mechanical, focused, integrative, architectural)"
            ]
        );
        let tiers: Vec<TaskTier> = parsed.tasks.iter().map(TaskDef::tier_class).collect();
        assert_eq!(
            tiers,
            [
                TaskTier::Mechanical,
                TaskTier::Architectural,
                TaskTier::Focused
            ]
        );
        assert!(
            parsed
                .validate()
                .contains(&"T3: missing or unknown tier".to_string())
        );
    }

    #[test]
    fn strip_embedded_code_removes_rust() {
        let input = r#"[meta]
plan = "test"

pub struct Foo {
    bar: String,
}

[[task]]
id = "T1"
title = "do thing"
"#;
        let result = strip_embedded_code(input);
        assert!(result.contains("[meta]"));
        assert!(result.contains("[[task]]"));
        assert!(!result.contains("pub struct"));
        assert!(!result.contains("bar: String"));
    }

    #[test]
    fn strip_embedded_code_removes_nested_fences() {
        let input = r#"[meta]
plan = "test"

```rust
fn main() {
    println!("hello");
}
```

[[task]]
id = "T1"
title = "do thing"
"#;
        let result = strip_embedded_code(input);
        assert!(result.contains("[meta]"));
        assert!(result.contains("[[task]]"));
        assert!(!result.contains("fn main"));
        assert!(!result.contains("println"));
    }

    #[test]
    fn strip_embedded_code_preserves_multiline_strings() {
        let input = r#"[meta]
plan = "test"

[[task]]
id = "T1"
title = "do thing"
description = """
pub struct Foo {
    bar: String,
}
"""
"#;
        let result = strip_embedded_code(input);
        assert!(result.contains("pub struct Foo"));
        assert!(result.contains("bar: String"));
    }

    #[test]
    fn strip_embedded_code_removes_rust_comments() {
        let input =
            "[meta]\nplan = \"test\"\n// This is a rust comment\n# This is a TOML comment\n";
        let result = strip_embedded_code(input);
        assert!(!result.contains("// This is a rust comment"));
        assert!(result.contains("# This is a TOML comment"));
    }

    #[test]
    fn strip_embedded_code_end_to_end_repair() {
        let raw = r#"Here is the plan:
```toml
[meta]
plan = "wire-prompt"
total = 1

pub struct SystemPromptBuilder {
    layers: Vec<String>,
}

impl SystemPromptBuilder {
    pub fn new() -> Self { Self { layers: vec![] } }
}

[[task]]
id = "T1"
title = "Wire the prompt builder"
status = "ready"
depends_on = []
```
And that's the plan.
"#;
        let parsed = TasksFile::parse_agent_output(raw);
        assert!(
            parsed.is_ok(),
            "Should parse after stripping Rust code: {parsed:?}"
        );
        let tasks = parsed.unwrap();
        assert_eq!(tasks.meta.plan, "wire-prompt");
        assert_eq!(tasks.tasks[0].id, "T1");
    }

    #[test]
    fn a_plan_runs_the_workspace_rungs_unless_it_opts_out() {
        let parse = |meta: &str| {
            let text = format!(
                r#"
[meta]
plan = "p"
{meta}

[[task]]
id = "T1"
title = "One task"
"#
            );
            TasksFile::parse_str(&text).expect("tasks.toml").meta
        };
        let unset = parse("");
        assert!(unset.runs_workspace_rungs());
        assert!(parse("workspace_rungs = true").runs_workspace_rungs());
        let opted_out = parse("workspace_rungs = false");
        assert!(!opted_out.runs_workspace_rungs());

        // A written plan keeps an explicit choice and adds none.
        let written = toml::to_string(&unset).expect("serialize meta");
        assert!(!written.contains("workspace_rungs"), "{written}");
        let written = toml::to_string(&opted_out).expect("serialize meta");
        assert!(written.contains("workspace_rungs = false"), "{written}");
    }

    // ─── fix_meta_name_field tests ────────────────────────────────────────

    #[test]
    fn fix_meta_name_field_replaces_name_with_plan() {
        let input = "[meta]\nname = \"my-feature\"\ntotal = 1\n\n[[task]]\nid = \"T1\"\n";
        let fixed = fix_meta_name_field(input);
        assert!(
            fixed.contains("plan = \"my-feature\""),
            "should replace name with plan: {fixed}"
        );
        assert!(
            !fixed.contains("name = "),
            "should remove name key: {fixed}"
        );
    }

    #[test]
    fn fix_meta_name_field_no_op_when_plan_already_present() {
        let input = "[meta]\nplan = \"my-feature\"\ntotal = 1\n\n[[task]]\nid = \"T1\"\n";
        let fixed = fix_meta_name_field(input);
        // Should be unchanged.
        assert_eq!(fixed, input);
    }

    #[test]
    fn fix_meta_name_field_no_op_when_no_meta() {
        let input = "[[task]]\nid = \"T1\"\nname = \"value\"\n";
        let fixed = fix_meta_name_field(input);
        // Should not touch task fields named 'name'.
        assert_eq!(fixed, input);
    }

    // ─── strip_trailing_prose tests ───────────────────────────────────────

    #[test]
    fn strip_trailing_prose_removes_explanation_after_toml() {
        let input = "[meta]\nplan = \"test\"\ntotal = 1\n\n[[task]]\nid = \"T1\"\nstatus = \"ready\"\n\nNote: this plan should be executed in order.\n";
        let stripped = strip_trailing_prose(input);
        assert!(
            !stripped.contains("Note:"),
            "should strip trailing note: {stripped}"
        );
        assert!(
            stripped.contains("[[task]]"),
            "should keep task block: {stripped}"
        );
    }

    #[test]
    fn strip_trailing_prose_keeps_valid_toml_only() {
        let input =
            "[meta]\nplan = \"p\"\ntotal = 1\n\n[[task]]\nid = \"T1\"\nstatus = \"ready\"\n";
        let stripped = strip_trailing_prose(input);
        // Should include all the TOML lines.
        assert!(stripped.contains("[[task]]"), "task block should survive");
        assert!(
            stripped.contains("status = \"ready\""),
            "value should survive"
        );
    }

    // ─── close_unclosed_strings multi-line string safety ─────────────────

    #[test]
    fn close_unclosed_strings_does_not_mangle_multiline_string() {
        // A TOML multi-line string: the internal content may have odd quote counts
        // but they must not be closed prematurely.
        let input = "description = \"\"\"\nThis has a \"quoted\" word.\nAnd another line.\n\"\"\"\nstatus = \"ready\"";
        let output = close_unclosed_strings(input);
        // The output should still be parseable TOML.
        let parsed = toml::from_str::<toml::Value>(&format!("[t]\n{output}"));
        assert!(
            parsed.is_ok(),
            "multi-line string should survive close_unclosed_strings: {parsed:?}\nOutput:\n{output}"
        );
    }

    // --- fix_meta_name_to_plan: semantic-level name->plan conversion ---

    #[test]
    fn fix_meta_name_to_plan_converts_name_to_plan() {
        // repair_toml leaves `name =` alone because it is syntactically valid TOML.
        // fix_meta_name_to_plan converts it at the semantic level.
        let raw = "[meta]\nname = \"my-feature\"\ntotal = 1\nstatus = \"ready\"\n\n[[task]]\nid = \"T1\"\ntitle = \"Do work\"\nstatus = \"ready\"\n";
        let fixed = fix_meta_name_to_plan(raw);
        assert!(
            fixed.contains("plan = \"my-feature\""),
            "should have plan key: {fixed}"
        );
        assert!(
            !fixed.contains("name = "),
            "should remove name key: {fixed}"
        );
        // Should still parse as TOML.
        let parsed = toml::from_str::<toml::Value>(&fixed);
        assert!(parsed.is_ok(), "fixed TOML should parse: {parsed:?}");
    }

    // ─── PlanMutation tests ───────────────────────────────────────────────

    const MUTATION_TEST_TASKS: &str = r#"
[meta]
plan = "test-plan"
total = 3
done = 1
status = "ready"

[[task]]
id = "T1"
title = "First task"
status = "pending"
tier = "focused"
depends_on = []

[[task]]
id = "T2"
title = "Second task"
status = "pending"
tier = "mechanical"
depends_on = ["T1"]

[[task]]
id = "T3"
title = "Third task"
status = "done"
tier = "mechanical"
depends_on = ["T2"]
"#;

    #[test]
    fn mutation_mark_task_done_changes_status_and_updates_meta() {
        let mut tasks = TasksFile::parse_str(MUTATION_TEST_TASKS).unwrap();
        let changed = tasks.apply_mutation(PlanMutation::MarkTaskDone {
            task_id: "T1".to_string(),
        });
        assert!(changed, "T1 should have changed from pending to done");
        let t1 = tasks.tasks.iter().find(|t| t.id == "T1").unwrap();
        assert_eq!(t1.status, "done");
        // meta.done should have incremented (T1=done, T3=done → 2)
        assert_eq!(
            tasks.meta.done, 2,
            "meta.done should be 2 after T1 marked done"
        );
        assert_eq!(tasks.meta.status, "ready", "not all tasks are done yet");
    }

    #[test]
    fn mutation_mark_task_done_is_idempotent() {
        let mut tasks = TasksFile::parse_str(MUTATION_TEST_TASKS).unwrap();
        let first = tasks.apply_mutation(PlanMutation::MarkTaskDone {
            task_id: "T3".to_string(),
        });
        assert!(
            !first,
            "T3 is already done; apply_mutation should return false"
        );
        assert_eq!(tasks.meta.done, 1, "meta.done should still be 1");
    }

    #[test]
    fn mutation_mark_task_failed_sets_failed_status() {
        let mut tasks = TasksFile::parse_str(MUTATION_TEST_TASKS).unwrap();
        let changed = tasks.apply_mutation(PlanMutation::MarkTaskFailed {
            task_id: "T2".to_string(),
            reason: "cargo test failed".to_string(),
        });
        assert!(changed);
        let t2 = tasks.tasks.iter().find(|t| t.id == "T2").unwrap();
        assert_eq!(t2.status, "failed");
    }

    #[test]
    fn mutation_skip_task_sets_skipped_status() {
        let mut tasks = TasksFile::parse_str(MUTATION_TEST_TASKS).unwrap();
        let changed = tasks.apply_mutation(PlanMutation::SkipTask {
            task_id: "T1".to_string(),
        });
        assert!(changed);
        let t1 = tasks.tasks.iter().find(|t| t.id == "T1").unwrap();
        assert_eq!(t1.status, "skipped");
    }

    #[test]
    fn mutation_retry_task_resets_to_pending() {
        let mut tasks = TasksFile::parse_str(MUTATION_TEST_TASKS).unwrap();
        // First mark T3 as failed, then retry it.
        tasks.apply_mutation(PlanMutation::MarkTaskFailed {
            task_id: "T3".to_string(),
            reason: "flaky".to_string(),
        });
        let changed = tasks.apply_mutation(PlanMutation::RetryTask {
            task_id: "T3".to_string(),
        });
        assert!(changed, "T3 should have changed from failed to pending");
        let t3 = tasks.tasks.iter().find(|t| t.id == "T3").unwrap();
        assert_eq!(t3.status, "pending");
    }

    #[test]
    fn mutation_unknown_task_id_returns_false() {
        let mut tasks = TasksFile::parse_str(MUTATION_TEST_TASKS).unwrap();
        let changed = tasks.apply_mutation(PlanMutation::MarkTaskDone {
            task_id: "DOES_NOT_EXIST".to_string(),
        });
        assert!(
            !changed,
            "unknown task id should return false without panicking"
        );
    }

    #[test]
    fn mutation_target_status_returns_correct_strings() {
        assert_eq!(
            PlanMutation::MarkTaskDone {
                task_id: "T".into()
            }
            .target_status(),
            Some("done")
        );
        assert_eq!(
            PlanMutation::MarkTaskFailed {
                task_id: "T".into(),
                reason: String::new()
            }
            .target_status(),
            Some("failed")
        );
        assert_eq!(
            PlanMutation::SkipTask {
                task_id: "T".into()
            }
            .target_status(),
            Some("skipped")
        );
        assert_eq!(
            PlanMutation::RetryTask {
                task_id: "T".into()
            }
            .target_status(),
            Some("pending")
        );
        assert_eq!(
            PlanMutation::UpdateTaskStatus {
                task_id: "T".into(),
                status: "active".into()
            }
            .target_status(),
            Some("active")
        );
    }

    #[test]
    fn apply_mutations_batch_marks_all_done_and_updates_meta_once() {
        let mut tasks = TasksFile::parse_str(MUTATION_TEST_TASKS).unwrap();
        let mutations = vec![
            PlanMutation::MarkTaskDone {
                task_id: "T1".to_string(),
            },
            PlanMutation::MarkTaskDone {
                task_id: "T2".to_string(),
            },
            // T3 is already done — this one is a no-op.
            PlanMutation::MarkTaskDone {
                task_id: "T3".to_string(),
            },
        ];
        let changed = tasks.apply_mutations(mutations);
        // Only T1 and T2 actually changed (T3 was already done).
        assert_eq!(changed, 2);
        assert_eq!(tasks.meta.done, 3);
        assert_eq!(tasks.meta.status, "complete");
    }

    #[test]
    fn write_round_trips_via_tmp_rename() {
        use std::fs;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("tasks.toml");

        let mut tasks = TasksFile::parse_str(MUTATION_TEST_TASKS).unwrap();
        tasks.apply_mutation(PlanMutation::MarkTaskDone {
            task_id: "T1".to_string(),
        });
        tasks.write(&path).expect("write should succeed");

        // Verify the file was created and the tmp file was cleaned up.
        assert!(path.exists(), "tasks.toml should exist");
        assert!(
            !dir.path().join(".tasks.toml.tmp").exists(),
            "tmp file should be cleaned up after rename"
        );

        // Parse the written file back and verify the mutation persisted.
        let reloaded = TasksFile::parse(&path).expect("parse round-trip");
        let t1 = reloaded.tasks.iter().find(|t| t.id == "T1").unwrap();
        assert_eq!(t1.status, "done");
        assert_eq!(reloaded.meta.done, 2); // T1 + T3
        fs::remove_dir_all(dir).ok();
    }

    fn caps(read: bool, write: bool, execute: bool) -> RoleCapabilities {
        RoleCapabilities {
            read,
            write,
            execute,
        }
    }

    #[test]
    fn role_capabilities_follow_enforcement() {
        assert_eq!(role_capabilities("implementer"), caps(true, true, true));
        assert_eq!(role_capabilities("architect"), caps(true, false, false));
        assert_eq!(role_capabilities("researcher"), caps(true, false, false));
        assert_eq!(role_capabilities("strategist"), caps(true, false, false));
        assert_eq!(role_capabilities("scribe"), caps(true, true, false));
        assert_eq!(role_capabilities("reviewer"), caps(true, false, true));
        assert_eq!(role_capabilities("quick-reviewer"), caps(true, false, true));
    }

    /// bug-db607b: an `auditor` task is a plan task like any other role with
    /// a bundled contract, so schema validation accepts it.
    #[test]
    fn an_auditor_task_passes_schema_validation() {
        let file = TasksFile::parse_str(
            r#"
[meta]
plan = "roles"

[[task]]
id = "T1"
title = "Audit the parser"
role = "auditor"
"#,
        )
        .expect("parse");

        let issues = file.validate_against_schema();

        assert!(
            !issues.iter().any(|issue| issue.contains("unknown role")),
            "{issues:?}"
        );
    }

    #[test]
    fn every_plan_role_has_a_contract_that_agrees_on_write() {
        for role in PLAN_TASK_ROLES {
            // A missing contract silently degrades to deny-all at dispatch.
            let contract = AgentContract::load_for_role_with_mode(role, ContractLoadMode::Strict)
                .unwrap_or_else(|error| panic!("plan role '{role}' has no contract: {error}"));
            // Tasks may clear the role's default denials (`denied_tools = []`),
            // so the contract alone must already decide write access.
            assert_eq!(
                contract.capabilities().write,
                role_capabilities(role).write,
                "role '{role}': contract and task defaults disagree on write access"
            );
            assert!(role_capabilities(role).read, "role '{role}' cannot read");
        }
    }

    #[test]
    fn write_capability_issues_flag_read_only_roles_with_files() {
        let tasks = TasksFile::parse_str(
            r#"
[meta]
plan = "roles"

[[task]]
id = "T1"
title = "Design"
role = "architect"
files = ["docs/design.md"]

[[task]]
id = "T2"
title = "Review"
role = "reviewer"
write_files = ["REVIEW.md"]

[[task]]
id = "T3"
title = "Build"
role = "implementer"
files = ["src/lib.rs"]

[[task]]
id = "T4"
title = "Quick review"
role = "quick-reviewer"

[[task]]
id = "T5"
title = "Docs"
role = "scribe"
files = ["README.md"]
"#,
        )
        .unwrap();

        let issues = tasks.write_capability_issues();
        let flagged: Vec<(&str, &str)> = issues
            .iter()
            .map(|issue| (issue.task_id.as_str(), issue.role.as_str()))
            .collect();
        assert_eq!(flagged, vec![("T1", "architect"), ("T2", "reviewer")]);
        let message = issues[0].to_string();
        assert!(message.contains("docs/design.md"), "{message}");
        assert!(message.contains("cannot write files"), "{message}");
        assert!(
            message.contains("(implementer, scribe, auto-fixer)"),
            "{message}"
        );
    }

    /// 3206: the key sets hold every key the parser reads. Each literal below
    /// lists every field of its type, so a field added to one breaks this test
    /// until it is set here, and then fails it until its key joins the set
    /// that `plan validate` checks each `tasks.toml` against (PLAN_043).
    #[test]
    fn key_sets_cover_every_parsed_field() {
        use roko_core::task::{
            TaskCategory, TaskComplexityBand, TaskContextWeight, TaskQualityProfile,
            TaskReasoningLevel, TaskSpeedPriority,
        };

        let some = || Some(vec!["x".to_string()]);
        let step = VerifyStep {
            phase: "test".into(),
            command: "cargo test -p roko-cli".into(),
            fail_msg: Some("failed".into()),
            timeout_ms: 1_000,
            scope: vec!["crates/roko-cli".into()],
            covers: vec!["AC1".into()],
            expect: Some(VerifyExpect::FailOnBase),
        };
        let ctx = TaskContext {
            read_files: vec![ReadFile {
                path: "crates/roko-cli/src/task_parser.rs".into(),
                lines: Some("1-10".into()),
                why: "the parser".into(),
            }],
            symbols: vec!["TaskDef".into()],
            anti_patterns: vec!["x".into()],
            prior_failures: vec!["x".into()],
            impact_acknowledgement: Some("x".into()),
        };
        let hints = TaskHints {
            category: Some(TaskCategory::Verification),
            complexity_band: Some(TaskComplexityBand::Complex),
            reasoning_level: Some(TaskReasoningLevel::High),
            speed_priority: Some(TaskSpeedPriority::Accuracy),
            preferred_model: Some("x".into()),
            preferred_provider: Some("x".into()),
            escalate_on_retry: Some(true),
            rung: Some("strong".into()),
            quality_profile: Some(TaskQualityProfile::Hardened),
            test_invariants: some(),
            context_weight: Some(TaskContextWeight::Deep),
            skills: some(),
            example_pattern: Some("x".into()),
            context_files: some(),
            plan_section: Some("x".into()),
            types_to_define: some(),
            formulas: some(),
            imports: some(),
            research_before_edit: Some(true),
            workspace: Some(WorkspaceKind::ScratchDir),
            parallel_group: Some("x".into()),
            exclusive_files: Some(false),
            tags: some(),
            dependency_tags: some(),
            fixture_keys: some(),
            sidecar_requirements: some(),
            integration_surfaces: some(),
        };
        let raw = TaskDefSerde {
            id: "T1".into(),
            title: "Check the key sets".into(),
            description: Some("x".into()),
            role: Some("implementer".into()),
            status: "ready".into(),
            tier: "focused".into(),
            frequency: Some(OperatingFrequency::Theta),
            model_hint: Some("x".into()),
            replan_strategy: Some(ReplanStrategy::Decompose),
            max_loc: Some(10),
            files: vec!["x".into()],
            allowed_tools: some(),
            denied_tools: some(),
            mcp_servers: some(),
            depends_on: vec!["T0".into()],
            depends_on_plan: vec!["p".into()],
            split_into: some(),
            context: Some(ctx.clone()),
            verify: vec![step.clone()],
            timeout_secs: Some(60),
            max_retries: 1,
            acceptance: vec!["x".into()],
            acceptance_contract: Some(toml::from_str("version = 1").expect("a contract")),
            accept: Some(TaskAccept::default()),
            domain: Some(TaskDomain::Code),
            estimated_minutes: Some(5),
            crates_touched: some(),
            spec: TaskSpec {
                goal: Some("x".into()),
                non_goals: vec!["x".into()],
                assumptions: vec!["x".into()],
                open_questions: vec!["x".into()],
                hidden: Some(TaskHidden {
                    suite: Some("auto".into()),
                    interface: vec!["x".into()],
                    properties: vec!["x".into()],
                }),
            },
            hints,
        };
        let meta = TaskMeta {
            plan: "keys".into(),
            title: Some("Keys".into()),
            iteration: 1,
            total: 1,
            done: 0,
            status: "ready".into(),
            superseded_by: Some("x".into()),
            max_parallel: Some(1),
            estimated_total_minutes: 5,
            skip_enrichment: true,
            failure_policy: Some(roko_core::config::PlanFailurePolicy::FailFast),
            workspace_rungs: Some(false),
            verify: vec![step.clone()],
            cold_verify: true,
            approval: Some(ApprovalMode::PerTask),
            allow_unverified: true,
            outbound: Some(roko_core::tool::OutboundPolicy::Stage),
            dropped_checks: Vec::new(),
            sources: vec!["docs/spec.md".into()],
        };

        let task = TaskDef::from(raw.clone());
        let tables = [
            ("[[task]] parse", toml::Value::try_from(&raw), TASK_KEYS),
            ("[[task]] write", toml::Value::try_from(&task), TASK_KEYS),
            ("[task.context]", toml::Value::try_from(&ctx), CONTEXT_KEYS),
            ("verify step", toml::Value::try_from(&step), VERIFY_KEYS),
            ("[meta]", toml::Value::try_from(&meta), META_KEYS),
        ];
        for (table, value, set) in tables {
            let value = value.expect("serialize");
            let keys = value.as_table().expect("a table").keys();
            for key in keys {
                assert!(
                    set.contains(&key.as_str()),
                    "{table}: `{key}` is not in its key set"
                );
            }
        }
        for set in [TASK_KEYS, CONTEXT_KEYS, VERIFY_KEYS, META_KEYS] {
            let unique: HashSet<&str> = set.iter().copied().collect();
            assert_eq!(
                unique.len(),
                set.len(),
                "a key set lists a key twice: {set:?}"
            );
        }
    }

    /// Every node on a cycle, sorted, and only those: a node that merely
    /// depends on a cycle, or that a cycle depends on, is not on it.
    #[test]
    fn detect_cycle_nodes_finds_every_node_on_a_cycle() {
        let deps = |edges: Vec<(&'static str, Vec<&'static str>)>| {
            edges
                .into_iter()
                .map(|(node, on)| (node, on.into_iter().collect::<BTreeSet<_>>()))
                .collect::<BTreeMap<_, _>>()
        };

        assert!(detect_cycle_nodes(&deps(vec![("a", vec![]), ("b", vec!["a"])])).is_empty());
        assert_eq!(detect_cycle_nodes(&deps(vec![("a", vec!["a"])])), ["a"]);
        assert_eq!(
            detect_cycle_nodes(&deps(vec![
                ("root", vec![]),
                ("x", vec!["root", "z"]),
                ("y", vec!["x"]),
                ("z", vec!["y"]),
                ("after", vec!["z"]),
                ("p", vec!["q"]),
                ("q", vec!["p"]),
            ])),
            ["p", "q", "x", "y", "z"]
        );
    }

    /// 3207: the TSS v1 fields parse into `TaskDef` and `VerifyStep`, and a
    /// rewrite of the `tasks.toml`, or of the JSON a Graph node carries, keeps
    /// every one. A file without them writes none of their keys, so it
    /// rewrites as before.
    #[test]
    fn tss_v1_fields_round_trip() {
        let content = r#"
[meta]
plan = "tss"

[[task]]
id = "T1"
title = "Rename user keys"
goal = "Every user:* key is stored under acct:* with its value unchanged."
non_goals = ["Do not modify bin/kvtool"]
assumptions = ["The store fits in memory"]
open_questions = ["Should a second run print anything?"]
acceptance = ["AC1: `kvtool list --prefix user:` prints nothing", "AC2: values are unchanged"]

[task.hidden]
suite = "auto"
interface = ["scripts/migrate_prefix.sh"]
properties = ["idempotent"]

[[task.verify]]
phase = "test"
command = "python3 -m unittest tests.visible.test_migrate"
covers = ["AC1", "AC2"]
expect = "fail_on_base"

[[task.verify]]
phase = "test"
command = "python3 -m unittest tests.visible.test_store"
expect = "pass_on_base"
"#;
        let parsed = TasksFile::parse_str(content).expect("parse the TSS v1 fields");
        let task = &parsed.tasks[0];
        let expected = TaskSpec {
            goal: Some("Every user:* key is stored under acct:* with its value unchanged.".into()),
            non_goals: vec!["Do not modify bin/kvtool".into()],
            assumptions: vec!["The store fits in memory".into()],
            open_questions: vec!["Should a second run print anything?".into()],
            hidden: Some(TaskHidden {
                suite: Some("auto".into()),
                interface: vec!["scripts/migrate_prefix.sh".into()],
                properties: vec!["idempotent".into()],
            }),
        };
        assert_eq!(task.spec, expected);
        let checks = |task: &TaskDef| -> Vec<(Vec<String>, Option<VerifyExpect>)> {
            task.verify
                .iter()
                .map(|step| (step.covers.clone(), step.expect))
                .collect()
        };
        let expected_checks = vec![
            (
                vec!["AC1".to_string(), "AC2".to_string()],
                Some(VerifyExpect::FailOnBase),
            ),
            (Vec::new(), Some(VerifyExpect::PassOnBase)),
        ];
        assert_eq!(checks(task), expected_checks);

        let rewritten = toml::to_string_pretty(&parsed).expect("write tasks.toml");
        let reread = TasksFile::parse_str(&rewritten).expect("read the rewrite");
        assert_eq!(reread.tasks[0].spec, expected, "{rewritten}");
        assert_eq!(checks(&reread.tasks[0]), expected_checks, "{rewritten}");
        let json = serde_json::to_value(task).expect("serialize TaskDef");
        let from_json: TaskDef = serde_json::from_value(json).expect("read the JSON back");
        assert_eq!(from_json.spec, expected);
        assert_eq!(checks(&from_json), expected_checks);

        let plain = TasksFile::parse_str(
            "[meta]\nplan = \"plain\"\n\n[[task]]\nid = \"T1\"\ntitle = \"Plain\"\n\n\
             [[task.verify]]\nphase = \"test\"\ncommand = \"cargo test\"\n",
        )
        .expect("parse a plain plan");
        assert_eq!(plain.tasks[0].spec, TaskSpec::default());
        let first = toml::to_string_pretty(&plain).expect("write");
        let second = toml::to_string_pretty(&TasksFile::parse_str(&first).expect("reread"))
            .expect("rewrite");
        assert_eq!(first, second);
        let written: toml::Value = toml::from_str(&first).expect("parse the rewrite");
        let task_keys = written["task"][0].as_table().expect("a task table");
        let step_keys = written["task"][0]["verify"][0]
            .as_table()
            .expect("a verify step");
        for key in [
            "goal",
            "non_goals",
            "assumptions",
            "open_questions",
            "hidden",
        ] {
            assert!(!task_keys.contains_key(key), "{key} written: {first}");
        }
        for key in ["covers", "expect"] {
            assert!(!step_keys.contains_key(key), "{key} written: {first}");
        }
    }

    /// 3207: the prompt sections show the goal, non-goals, assumptions and
    /// hidden-test hook, never the hook's suite, and nothing for a task
    /// without them.
    #[test]
    fn tss_sections_show_what_the_task_sets() {
        let mut task = TasksFile::parse_str(
            "[meta]\nplan = \"p\"\n\n[[task]]\nid = \"T1\"\ntitle = \"Plain\"\n",
        )
        .expect("parse")
        .tasks
        .remove(0);
        assert!(task.tss_sections().is_empty());

        task.spec = TaskSpec {
            goal: Some("Exits 0.".into()),
            non_goals: vec!["Keep the signature".into()],
            assumptions: Vec::new(),
            open_questions: Vec::new(),
            hidden: Some(TaskHidden {
                suite: Some("suite-9".into()),
                interface: vec!["src/lib.rs::run".into()],
                properties: vec!["empty input".into()],
            }),
        };
        assert_eq!(
            task.tss_sections(),
            "\n## Goal\nExits 0.\n\n## Non-goals\n- Keep the signature\n\n## Hidden tests\n\
             A hidden test suite checks this task.\n- Interface: `src/lib.rs::run`\n\
             - Property: empty input\n"
        );
    }

    #[test]
    fn strsim_distance_basic() {
        assert_eq!(strsim_distance("phase", "phase"), 0);
        assert_eq!(strsim_distance("pha", "phase"), 2);
        assert_eq!(strsim_distance("stat", "status"), 2);
        assert_eq!(strsim_distance("", "abc"), 3);
        assert_eq!(strsim_distance("abc", ""), 3);
    }

    #[test]
    fn suggest_correction_finds_typos() {
        assert_eq!(
            suggest_field_correction("pha", VERIFY_KEYS),
            Some("phase".to_string())
        );
        assert_eq!(
            suggest_field_correction("stat", TASK_KEYS),
            Some("status".to_string())
        );
        assert_eq!(
            suggest_field_correction("verfy", TASK_KEYS),
            Some("verify".to_string())
        );
        // A typo-table correction counts only for a key of the table checked.
        assert_eq!(suggest_field_correction("desc", META_KEYS), None);
        // Unknown field with no close match returns None.
        assert_eq!(suggest_field_correction("zzzzunknown", TASK_KEYS), None);
    }
}
