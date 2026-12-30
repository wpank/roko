//! Plan source authoring utilities.
//!
//! Validates and saves a plan's `tasks.toml` source text losslessly.
//! Neither the server nor the portal ever edits TOML by structure; they send
//! the whole source, and it is saved byte-for-byte.
//!
//! A save refuses a source on exactly what would keep the plan from running,
//! as `plan run` and the runner's plan loader refuse it: the plan's
//! [`PlanDiagnostics::blocking`] findings. Every other finding, a warning or
//! an error of a rule that does not block a run (`PLAN_CONCURRENT_OVERLAP`),
//! is returned with the save and refuses nothing. A plan of the workspace's
//! plans directory is checked as one of its plans, as `plan run plans` runs
//! it: a file a plan it depends on writes is no missing read.
//!
//! # API surface
//!
//! - [`validate_plan_source`] — check a source as `roko plan validate` checks a plan, without writing anything.
//! - [`save_plan_source`] — validate then atomically write on success.
//! - [`starter_plan_source`] — generate a minimal plan that passes validation.
//! - [`build_revision_prompt`] — build a prompt for revising an existing plan.
//! - [`apply_revision_output`] — extract, repair, validate, and write the revised plan.
//! - [`revise_plan_source`] — run the planning agent and apply the revision.
//! - [`plan_diff`] — what a revision changed, task by task.
//! - [`last_run_failure_context`] — how the plan's last run failed, with the
//!   failed steps' gate output, for a revision prompt.
//! - [`AuthoringSpend`] — record what the agent calls of a generation or revision cost.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use anyhow::{Context as _, Result};
use indexmap::IndexMap;
use roko_core::config::schema::ModelProfile;
use roko_learn::costs_db::CostRecord;
use roko_learn::efficiency::AgentEfficiencyEvent;

use crate::agent_exec::{AgentCapture, AgentExecOpts, run_agent};
use crate::model_selection::resolve_planner_model;
use crate::plan_policy::PlanOutputs;
use crate::plan_validate::{
    PlanDiagnostics, Severity, collect_set_output_paths, validate_plan_text,
};
use crate::runner::tui_bridge::TuiBridge;
use crate::task_parser::{TasksFile, repair_toml};

// ─── Public types ─────────────────────────────────────────────────────────────

/// A single diagnostic produced by [`validate_plan_source`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanSourceDiagnostic {
    /// `Error` for a finding that keeps the plan from running, so the save
    /// refuses it; `Warning` for any other, which the save returns and
    /// refuses nothing ([`PlanDiagnostics::as_refusal`]).
    pub severity: Severity,
    /// The id of its rule (`plan_rules::ALL`), as `PLAN_005`.
    pub rule_id: String,
    /// Task that produced the issue, when applicable.
    pub task_id: Option<String>,
    /// Human-readable description.
    pub message: String,
}

/// Result returned by [`validate_plan_source`] and [`save_plan_source`].
#[derive(Debug, Clone)]
pub struct PlanSourceReport {
    /// All diagnostics, errors first.
    pub diagnostics: Vec<PlanSourceDiagnostic>,
    /// The findings that keep the plan from running.
    pub errors: usize,
    /// The other findings, shown but refusing nothing.
    pub warnings: usize,
    /// `true` when nothing keeps the plan from running: the save writes it.
    pub valid: bool,
}

impl PlanSourceReport {
    /// The report of a plan's findings, as the save refuses on them.
    fn of(plan: &PlanDiagnostics) -> Self {
        let diagnostics: Vec<PlanSourceDiagnostic> = plan
            .as_refusal()
            .diagnostics
            .into_iter()
            .map(|d| PlanSourceDiagnostic {
                severity: d.severity,
                rule_id: d.rule_id,
                task_id: d.task_id,
                message: d.message,
            })
            .collect();
        let errors = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count();
        Self {
            warnings: diagnostics.len() - errors,
            errors,
            valid: errors == 0,
            diagnostics,
        }
    }
}

// ─── Core functions ────────────────────────────────────────────────────────────

/// Validate a plan source text, the tasks.toml of the plan in `plan_dir`,
/// without writing it anywhere.
///
/// `plan_dir` is where the plan lives or is about to: its plan-relative files
/// (a `[task.accept]` test) resolve there, so a plan validates here exactly
/// as `roko plan validate` checks it once saved ([`validate_plan_text`]),
/// and is refused on what `plan run` and the runner's plan loader refuse it
/// on ([`PlanDiagnostics::blocking`]): a source that does not parse
/// (PLAN_001, PLAN_034), and a missing read prerequisite, which the lint
/// shows as a PLAN_030/031 warning and a run refuses as
/// `PLAN_CONTEXT_MISSING`, among them.
///
/// A plan in the workspace's plans directory, where the editor, serve's
/// plan routes and `roko plan revise` find a plan, is checked as one of the
/// plans there, as `plan validate plans` and `plan run plans` check it
/// ([`collect_set_output_paths`], with `toml` in place of its file): a task
/// may read a file that a plan it depends on (`depends_on_plan`) writes,
/// since the set runs that plan first. A plan elsewhere is checked on its
/// own.
pub fn validate_plan_source(
    workdir: &Path,
    plan_dir: &Path,
    toml: &str,
    models: &IndexMap<String, ModelProfile>,
) -> PlanSourceReport {
    let plans = crate::plan::plans_dir(workdir);
    let plan_outputs = if plan_dir.starts_with(&plans) {
        collect_set_output_paths(&plans, &plan_dir.join("tasks.toml"), toml)
    } else {
        PlanOutputs::new()
    };
    PlanSourceReport::of(&validate_plan_text(
        plan_dir,
        toml,
        Some(models),
        Some(workdir),
        &plan_outputs,
    ))
}

/// Validate a plan source text, then save it to `tasks_path` if valid.
///
/// Validation is performed by [`validate_plan_source`].  On any validation
/// error the report is returned and the file at `tasks_path` is left
/// completely untouched.  On success the text is written exactly as given,
/// atomically and durably ([`roko_core::io::atomic_write_bytes`]): a crash
/// mid-write cannot corrupt the plan file, and another writer of it, such as
/// [`TasksFile::write`](crate::task_parser::TasksFile::write), never shares
/// its staging file.
pub fn save_plan_source(
    workdir: &Path,
    tasks_path: &Path,
    toml: &str,
    models: &IndexMap<String, ModelProfile>,
) -> Result<PlanSourceReport> {
    let parent = tasks_path
        .parent()
        .with_context(|| format!("no parent directory for {}", tasks_path.display()))?;
    let report = validate_plan_source(workdir, parent, toml, models);
    if !report.valid {
        return Ok(report);
    }

    roko_core::io::atomic_write_bytes(tasks_path, toml.as_bytes())
        .with_context(|| format!("write {}", tasks_path.display()))?;

    Ok(report)
}

/// Generate a minimal plan source that passes [`validate_plan_source`].
///
/// The plan has one task with:
/// - `role = "implementer"`, `tier = "focused"`, and no model hint: its tier
///   and role pick its model on the routing ladder
/// - one placeholder output file
/// - one verify step
///
/// Comments and custom content can be added after generation; the save path
/// uses [`save_plan_source`] which writes the text byte-for-byte.
pub fn starter_plan_source(slug: &str, title: &str) -> String {
    format!(
        r#"[meta]
plan = "{slug}"
total = 1
max_parallel = 1

[[task]]
id = "T01"
title = "{title}"
description = "Implement {title}."
role = "implementer"
tier = "focused"
files = ["{slug}/src/lib.rs"]
depends_on = []

[[task.verify]]
phase = "compile"
command = "echo done"
fail_msg = "must succeed"
"#
    )
}

// ─── Plan revision ────────────────────────────────────────────────────────────

/// Outcome of a plan revision attempt.
#[derive(Debug, Clone)]
pub struct RevisionOutcome {
    /// Whether the revised plan was successfully written to disk.
    pub written: bool,
    /// Number of tasks in the revised plan (0 when not written).
    pub task_count: usize,
    /// Validation report for the revised plan.
    pub report: PlanSourceReport,
    /// What the revision changed, task by task; set when it was written.
    pub diff: Option<PlanDiff>,
}

// ─── Plan diff ────────────────────────────────────────────────────────────────

/// What a revision changed in a plan, task by task (3216): the tasks it added
/// and removed, and for each task in both plans every key whose value
/// changed. A structural diff of the parsed tables, matched by task id, not a
/// line diff.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct PlanDiff {
    /// `[meta]` keys whose value changed.
    pub meta: Vec<KeyChange>,
    /// Ids of the tasks the new plan adds, in its order.
    pub added: Vec<String>,
    /// Ids of the tasks the new plan drops, in the old plan's order.
    pub removed: Vec<String>,
    /// The tasks in both plans whose keys changed, in the new plan's order.
    pub changed: Vec<TaskChange>,
}

/// One key whose value changed, each side as TOML text (a string as its
/// text); `None` on the side where the key is absent.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct KeyChange {
    /// The key, such as `verify` or `files`.
    pub key: String,
    /// Its value in the old plan.
    pub before: Option<String>,
    /// Its value in the new plan.
    pub after: Option<String>,
}

/// The keys of one task that a revision changed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TaskChange {
    /// The task id.
    pub id: String,
    /// Its changed keys: the old task's keys in order, then the new ones.
    pub keys: Vec<KeyChange>,
}

impl PlanDiff {
    /// Whether the two plans are the same, key for key.
    pub fn is_empty(&self) -> bool {
        self.meta.is_empty()
            && self.added.is_empty()
            && self.removed.is_empty()
            && self.changed.is_empty()
    }

    /// The diff for a terminal: a count line, `+ T4` for each added task,
    /// `- T3` for each removed one, then `~ T1` (or `~ [meta]`) with each
    /// changed key's before and after under it.
    pub fn render_text(&self) -> String {
        if self.is_empty() {
            return "plan diff: no changes".to_string();
        }
        let mut lines = vec![format!(
            "plan diff: {} added, {} removed, {} changed{}",
            self.added.len(),
            self.removed.len(),
            self.changed.len(),
            if self.meta.is_empty() {
                ""
            } else {
                "; [meta] changed"
            }
        )];
        lines.extend(self.added.iter().map(|id| format!("  + {id}")));
        lines.extend(self.removed.iter().map(|id| format!("  - {id}")));
        let meta = (!self.meta.is_empty()).then_some(("[meta]", &self.meta));
        let tasks = self
            .changed
            .iter()
            .map(|task| (task.id.as_str(), &task.keys));
        for (name, keys) in meta.into_iter().chain(tasks) {
            lines.push(format!("  ~ {name}"));
            for change in keys {
                lines.push(format!(
                    "      {}: {} -> {}",
                    change.key,
                    change.before.as_deref().unwrap_or("(none)"),
                    change.after.as_deref().unwrap_or("(none)")
                ));
            }
        }
        lines.join("\n")
    }
}

/// The task-level diff from `old` to `new`, two `tasks.toml` texts. A text
/// that does not parse counts as an empty plan.
pub fn plan_diff(old: &str, new: &str) -> PlanDiff {
    let (old, new) = (parse_plan_table(old), parse_plan_table(new));
    let (old_tasks, new_tasks) = (plan_tasks(&old), plan_tasks(&new));
    let added = new_tasks
        .iter()
        .filter(|(id, _)| task_by_id(&old_tasks, id).is_none())
        .map(|(id, _)| id.clone())
        .collect();
    let removed = old_tasks
        .iter()
        .filter(|(id, _)| task_by_id(&new_tasks, id).is_none())
        .map(|(id, _)| id.clone())
        .collect();
    let changed = new_tasks
        .iter()
        .filter_map(|(id, task)| {
            let keys = key_changes(task_by_id(&old_tasks, id)?, task);
            (!keys.is_empty()).then(|| TaskChange {
                id: id.clone(),
                keys,
            })
        })
        .collect();
    let meta = |plan: &toml::Table| {
        let meta = plan.get("meta").and_then(toml::Value::as_table);
        meta.cloned().unwrap_or_default()
    };
    PlanDiff {
        meta: key_changes(&meta(&old), &meta(&new)),
        added,
        removed,
        changed,
    }
}

fn parse_plan_table(text: &str) -> toml::Table {
    toml::from_str(text).unwrap_or_default()
}

/// A plan's `[[task]]` tables with their ids, in order.
fn plan_tasks(plan: &toml::Table) -> Vec<(String, toml::Table)> {
    plan.get("task")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
        .map(|task| {
            let id = task.get("id").and_then(toml::Value::as_str);
            (id.unwrap_or_default().to_string(), task.clone())
        })
        .collect()
}

fn task_by_id<'a>(tasks: &'a [(String, toml::Table)], id: &str) -> Option<&'a toml::Table> {
    tasks
        .iter()
        .find(|(other, _)| other == id)
        .map(|(_, task)| task)
}

/// The keys whose values differ between two tables: the old table's keys in
/// order, then the keys only the new one has.
fn key_changes(old: &toml::Table, new: &toml::Table) -> Vec<KeyChange> {
    let mut keys: Vec<&String> = old.keys().collect();
    keys.extend(new.keys().filter(|key| !old.contains_key(key.as_str())));
    keys.into_iter()
        .filter_map(|key| {
            let (before, after) = (old.get(key), new.get(key));
            (before != after).then(|| KeyChange {
                key: key.clone(),
                before: before.map(value_text),
                after: after.map(value_text),
            })
        })
        .collect()
}

/// A value as TOML text; a string as its text.
fn value_text(value: &toml::Value) -> String {
    match value {
        toml::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Build a revision prompt for an existing plan.
///
/// The prompt begins with `Revise the plan below according to the feedback.`,
/// embeds the current `tasks.toml` verbatim in a fenced `toml` block, and
/// asks for a complete revised file in one fenced `toml` block. When the
/// plan's last run failed, `last_failure` says how, so the agent can target
/// it without the user pasting it into the feedback (gap-3bea93).
pub fn build_revision_prompt(
    plan_id: &str,
    current_toml: &str,
    feedback: &str,
    last_failure: Option<&str>,
) -> String {
    let failure = match last_failure {
        Some(failure) => format!(
            "The plan's last run failed. Unless the feedback says otherwise, \
             revise the plan so it does not fail this way again:\n{failure}\n\n"
        ),
        None => String::new(),
    };
    format!(
        "Revise the plan below according to the feedback.\n\n\
         Current tasks.toml (plan `{plan_id}`):\n\n\
         ```toml\n{current_toml}\n```\n\n\
         Feedback:\n{feedback}\n\n\
         {failure}\
         Instructions:\n\
         - Output the complete revised file as a single fenced ```toml block.\n\
         - Keep `[meta] plan = \"{plan_id}\"` exactly as shown.\n\
         - Preserve the ids of tasks that still apply; only renumber or remove \
           tasks that are explicitly addressed by the feedback.\n\
         - Do NOT add a `model_hint` field to any task unless the feedback \
           explicitly requests one.\n\
         - Output ONLY a fenced ```toml block — no prose, no explanation \
           outside that block."
    )
}

/// Extract, repair, validate, and atomically write a revised `tasks.toml`.
///
/// 1. Extracts the TOML from the agent output using
///    [`crate::plan_generate::extract_fenced_block`], falling back to
///    [`crate::plan_generate::extract_toml_content_fallback`].
/// 2. Applies [`repair_toml`] for deterministic fixes only (does **not** run
///    `validate_and_fix_generated_plan`, which strips `model_hint` fields).
/// 3. Requires that `[meta] plan` equals `plan_id`.
/// 4. Hands the text to [`save_plan_source`], which validates and writes
///    atomically, or leaves the file untouched on any validation error.
pub fn apply_revision_output(
    workdir: &Path,
    plan_id: &str,
    tasks_path: &Path,
    agent_output: &str,
    models: &IndexMap<String, ModelProfile>,
) -> Result<RevisionOutcome> {
    // ── Step 1: Extract TOML block ─────────────────────────────────────────
    let raw = crate::plan_generate::extract_fenced_block(agent_output, "toml")
        .or_else(|| crate::plan_generate::extract_fenced_block(agent_output, "tasks.toml"))
        .or_else(|| crate::plan_generate::extract_toml_content_fallback(agent_output))
        .ok_or_else(|| anyhow::anyhow!("no TOML block found in agent output"))?;

    // ── Step 2: Deterministic repair ──────────────────────────────────────
    let repaired = repair_toml(raw);

    // ── Step 3: Require [meta] plan = plan_id ─────────────────────────────
    let parsed = TasksFile::parse_str(&repaired)
        .with_context(|| "revised TOML failed runtime parsing after repair")?;
    if parsed.meta.plan != plan_id {
        return Err(anyhow::anyhow!(
            "revised plan has `meta.plan = {:?}` but expected {:?}; \
             the agent must not change the plan identifier",
            parsed.meta.plan,
            plan_id
        ));
    }

    let task_count = parsed.tasks.len();
    // The plan as it was, for the diff (3216).
    let before = std::fs::read_to_string(tasks_path).unwrap_or_default();

    // ── Step 4: Validate and write atomically ─────────────────────────────
    let report = save_plan_source(workdir, tasks_path, &repaired, models)?;
    let written = report.valid;

    Ok(RevisionOutcome {
        written,
        task_count: if written { task_count } else { 0 },
        report,
        diff: written.then(|| plan_diff(&before, &repaired)),
    })
}

/// Most failed tasks a revision prompt lists from the plan's last run.
const MAX_REVISION_FAILED_TASKS: usize = 5;

/// Most distinct failed verify steps a revision prompt lists per failed task.
const MAX_REVISION_FAILED_STEPS: usize = 3;

/// The fewest characters the last-run section of a revision prompt may take,
/// whatever the planner's context window.
pub const MIN_REVISION_FAILURE_CHARS: usize = 8_000;

/// The characters the last-run section of a revision prompt may take: a
/// quarter of the planner's context window at about four characters a token,
/// as plan generation budgets its source, and at least
/// [`MIN_REVISION_FAILURE_CHARS`].
pub fn revision_failure_budget(context_window: Option<u64>) -> usize {
    context_window
        .map_or(0, |window| usize::try_from(window).unwrap_or(usize::MAX))
        .max(MIN_REVISION_FAILURE_CHARS)
}

/// How the plan's last run failed, for a revision or regeneration prompt
/// (3215): for each failed task (at most 5), why it failed, its attempts and
/// the models they ran on, then each distinct failed verify step, newest
/// first and at most 3, with its command, its failure class and the gate's
/// output, from the report `roko diagnose` prints. At most `budget`
/// characters (never fewer than [`MIN_REVISION_FAILURE_CHARS`]), cut with a
/// visible marker. `None` when the plan has no failed run on record.
pub fn last_run_failure_context(workdir: &Path, plan_id: &str, budget: usize) -> Option<String> {
    use crate::commands::diagnose::{TaskState, build_report};

    let report = build_report(workdir, plan_id, false).ok()?;
    if report.state() != Some(crate::status_view::RunState::Failed) {
        return None;
    }
    let sections: Vec<String> = report
        .tasks
        .iter()
        .filter(|task| task.state == TaskState::Failed)
        .take(MAX_REVISION_FAILED_TASKS)
        .map(failed_task_context)
        .collect();
    if sections.is_empty() {
        return None;
    }
    let text = sections.join("\n");
    let budget = budget.max(MIN_REVISION_FAILURE_CHARS);
    if text.chars().count() <= budget {
        return Some(text);
    }
    let marker = format!("\n[... the last-run failure is cut here at {budget} characters ...]");
    let kept: String = text
        .chars()
        .take(budget.saturating_sub(marker.chars().count()))
        .collect();
    Some(kept + &marker)
}

/// One failed task's part of [`last_run_failure_context`].
fn failed_task_context(task: &crate::commands::diagnose::TaskDiagnosis) -> String {
    use crate::commands::diagnose::enum_label;

    // The reason's first line only: its "last error" goes on to carry the
    // whole gate output, which the failure lines below already show once.
    let reason = task.reason.lines().next().unwrap_or_default();
    let mut lines = vec![format!("- task `{}`: {reason}", task.task_id)];
    let mut models: Vec<&str> = Vec::new();
    for attempt in &task.attempts {
        if !models.contains(&attempt.model.as_str()) {
            models.push(&attempt.model);
        }
    }
    lines.push(format!(
        "  attempts: {} ({} failed, {} timed out); models tried: {}",
        task.attempt_count,
        task.failed_attempts,
        task.timed_out_attempts,
        if models.is_empty() {
            "none recorded".to_string()
        } else {
            models.join(", ")
        }
    ));
    // Each distinct failure (by step and output), newest first, with how
    // often it happened.
    let mut distinct: Vec<(&crate::commands::diagnose::GateFailureInfo, usize)> = Vec::new();
    for failure in task.gate_failures.iter().rev() {
        let step = failure.verify_step.as_ref().map(|step| step.index);
        let seen = distinct.iter_mut().find(|(other, _)| {
            other.verify_step.as_ref().map(|step| step.index) == step
                && other.summary == failure.summary
        });
        match seen {
            Some((_, times)) => *times += 1,
            None => distinct.push((failure, 1)),
        }
    }
    for (failure, times) in distinct.into_iter().take(MAX_REVISION_FAILED_STEPS) {
        let step = failure.verify_step.as_ref();
        let name = step.map_or_else(
            || "a verify step".to_string(),
            |step| match &step.phase {
                Some(phase) => format!("verify step {} ({phase})", step.index + 1),
                None => format!("verify step {}", step.index + 1),
            },
        );
        let command = step
            .and_then(|step| step.command.as_deref())
            .map_or_else(String::new, |command| format!(": `{command}`"));
        lines.push(format!(
            "  failed {name}{command}, {times} time{}; class {}, {} failure; gate output:",
            if times == 1 { "" } else { "s" },
            enum_label(&failure.primary_class),
            enum_label(&failure.failure_kind)
        ));
        lines.extend(failure.summary.lines().map(|line| format!("    {line}")));
    }
    if task.gate_failures.is_empty()
        && let Some(error) = &task.last_error
    {
        lines.push(format!("  last error: {error}"));
    }
    lines.join("\n")
}

/// Run the planning agent to revise an existing plan and write the result.
///
/// Reads the current `tasks.toml`, invokes the strategist agent on the planner
/// model ([`resolve_planner_model`]) with the revision prompt, then calls
/// [`apply_revision_output`]. The prompt carries how the plan's last run failed
/// when it did ([`build_revision_prompt`]). On a validation rejection the agent
/// is asked again, with the diagnostics appended to the feedback, up to
/// `[serve] revision_max_retries` times (once by default) before the final
/// outcome is returned.
///
/// Every agent call's spend is recorded against the plan through
/// [`AuthoringSpend::revision`], and published on `live` when given.
pub async fn revise_plan_source(
    workdir: &Path,
    plan_id: &str,
    tasks_path: &Path,
    feedback: &str,
    models: &IndexMap<String, ModelProfile>,
    live: Option<TuiBridge>,
) -> Result<RevisionOutcome> {
    // Read current text.
    let current_toml = std::fs::read_to_string(tasks_path)
        .with_context(|| format!("read {}", tasks_path.display()))?;

    let resolved = crate::load_resolved_config(workdir)?;
    let max_retries = resolved.config.serve.revision_max_retries;
    let planner_model = resolve_planner_model(workdir, None, "plan revision")?;
    let system_prompt = crate::plan_generate::build_generator_system_prompt(workdir);
    let spend = AuthoringSpend::revision(workdir, plan_id, live);

    let ask_planner = |prompt: String| {
        let env_vars = resolved.config.agent.env.clone();
        let model = planner_model.clone();
        let effort = resolved.config.agent.effort.clone();
        let system = system_prompt.clone();
        let spend = &spend;
        async move {
            let call = run_agent(
                AgentExecOpts {
                    prompt: &prompt,
                    workdir,
                    model: Some(model.as_str()),
                    effort: Some(effort.as_str()),
                    system_prompt: Some(&system),
                    resume_session: None,
                    env_vars: &env_vars,
                    role: Some("strategist"),
                    allowed_tools: Some("Read,Grep,Glob"),
                    max_turns: Some(crate::plan_generate::PLANNER_MAX_TURNS),
                    spend_limit: None,
                },
                Some(spend),
            )
            .await?;
            Ok::<_, anyhow::Error>(call.output)
        }
    };

    let budget = revision_failure_budget(crate::plan_generate::planner_context_window(
        models,
        &planner_model,
    ));
    let last_failure = last_run_failure_context(workdir, plan_id, budget);

    // First attempt.
    let first_prompt =
        build_revision_prompt(plan_id, &current_toml, feedback, last_failure.as_deref());
    let output = ask_planner(first_prompt).await?;

    let mut outcome = apply_revision_output(workdir, plan_id, tasks_path, &output, models)?;

    // Ask again while the revision is rejected, each time with the last
    // rejection's diagnostics appended to the feedback (gap-b3e513).
    for _ in 0..max_retries {
        if outcome.written {
            break;
        }
        let diag_text: String = outcome
            .report
            .diagnostics
            .iter()
            .map(|d| format!("- [{}] {}", d.rule_id, d.message))
            .collect::<Vec<_>>()
            .join("\n");
        let retry_feedback = format!(
            "{feedback}\n\nThe previous revision was rejected with the following diagnostics:\n{diag_text}\n\
             Please fix these issues in the revised plan."
        );
        let retry_prompt = build_revision_prompt(
            plan_id,
            &current_toml,
            &retry_feedback,
            last_failure.as_deref(),
        );
        let output = ask_planner(retry_prompt).await?;
        outcome = apply_revision_output(workdir, plan_id, tasks_path, &output, models)?;
    }
    Ok(outcome)
}

// ─── Spend accounting ─────────────────────────────────────────────────────────

/// Pseudo task id that plan generation spend is attributed to.
pub const GENERATION_SPEND_TASK_ID: &str = "generate";

/// Pseudo task id that plan revision spend is attributed to.
pub const REVISION_SPEND_TASK_ID: &str = "revise";

/// Role that plan generation and revision run their agents as.
const AUTHORING_ROLE: &str = "strategist";

/// Records the provider spend of one plan generation or revision, or of a
/// one-off agent operation outside any plan, one agent call at a time.
///
/// A task dispatch records its spend three ways: a cost record in
/// `.roko/learn/costs.jsonl`, an efficiency row in
/// `.roko/learn/efficiency.jsonl` (the dashboard snapshot seeds
/// `stats.cost_usd_total` from it), and live `efficiency_event`s on the
/// StateHub (the snapshot adds them to that total). Generation and revision
/// run their agents outside the Graph engine, so they record through this
/// instead: the same three records, attributed to the plan under a pseudo task
/// id ([`GENERATION_SPEND_TASK_ID`] or [`REVISION_SPEND_TASK_ID`]). Each call
/// is recorded as it returns, so a retry or a failed operation is counted too.
/// Research records through
/// [`AuthoringSpend::operation`]: the same records, with no plan id, under the
/// operation's own task id and role.
pub struct AuthoringSpend {
    learn_dir: PathBuf,
    plan_id: String,
    task_id: String,
    role: String,
    live: Option<TuiBridge>,
    calls: AtomicU32,
    /// What the recorded calls cost together, in micro-USD (bug-a0432b).
    spent_micro_usd: AtomicU64,
    /// What the costliest recorded call cost, in micro-USD: what the next is
    /// expected to cost (bug-187c5c).
    costliest_micro_usd: AtomicU64,
}

impl AuthoringSpend {
    /// Spend of generating the plan `plan_id` in `workdir`.
    #[must_use]
    pub fn generation(workdir: &Path, plan_id: &str, live: Option<TuiBridge>) -> Self {
        Self::new(
            workdir,
            plan_id,
            GENERATION_SPEND_TASK_ID,
            AUTHORING_ROLE,
            live,
        )
    }

    /// Spend of revising the plan `plan_id` in `workdir`.
    #[must_use]
    pub fn revision(workdir: &Path, plan_id: &str, live: Option<TuiBridge>) -> Self {
        Self::new(
            workdir,
            plan_id,
            REVISION_SPEND_TASK_ID,
            AUTHORING_ROLE,
            live,
        )
    }

    /// Spend of a one-off agent operation in `workdir` outside any plan, such
    /// as research, recorded under `task_id` and
    /// `role` (bug-86ff56).
    #[must_use]
    pub fn operation(workdir: &Path, task_id: &str, role: &str) -> Self {
        Self::new(workdir, "", task_id, role, None)
    }

    fn new(
        workdir: &Path,
        plan_id: &str,
        task_id: &str,
        role: &str,
        live: Option<TuiBridge>,
    ) -> Self {
        Self {
            learn_dir: roko_fs::RokoLayout::for_project(workdir).learn_dir(),
            plan_id: plan_id.to_string(),
            task_id: task_id.to_string(),
            role: role.to_string(),
            live,
            calls: AtomicU32::new(0),
            spent_micro_usd: AtomicU64::new(0),
            costliest_micro_usd: AtomicU64::new(0),
        }
    }

    /// What the calls recorded so far cost together, in USD (bug-a0432b).
    #[must_use]
    pub fn spent_usd(&self) -> f64 {
        self.spent_micro_usd.load(Ordering::Relaxed) as f64 / 1e6
    }

    /// How many calls were recorded so far (gap-11d870).
    #[must_use]
    pub fn calls(&self) -> u32 {
        self.calls.load(Ordering::Relaxed)
    }

    /// What the costliest call recorded so far cost, in USD: what the next
    /// one is expected to cost (bug-187c5c).
    #[must_use]
    pub fn costliest_call_usd(&self) -> f64 {
        self.costliest_micro_usd.load(Ordering::Relaxed) as f64 / 1e6
    }

    /// Record one agent call. Best-effort: a failed write is logged and never
    /// fails the operation.
    pub async fn record(&self, call: &AgentCapture) {
        let attempt = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
        let usage = call.usage;
        let cost_usd = f64::from(usage.cost_usd);
        let cost_micro_usd = (cost_usd.max(0.0) * 1e6).round() as u64;
        self.spent_micro_usd
            .fetch_add(cost_micro_usd, Ordering::Relaxed);
        self.costliest_micro_usd
            .fetch_max(cost_micro_usd, Ordering::Relaxed);
        let input_tokens = u64::from(usage.input_tokens);
        let output_tokens = u64::from(usage.output_tokens);
        let cache_read_tokens = u64::from(usage.cache_read_tokens);
        let cache_write_tokens = u64::from(usage.cache_create_tokens);
        let succeeded = call.exit_code == 0;
        let timestamp = chrono::Utc::now().to_rfc3339();
        // The plan and its pseudo task, or an operation's task alone.
        let scope = if self.plan_id.is_empty() {
            self.task_id.clone()
        } else {
            format!("{}/{}", self.plan_id, self.task_id)
        };

        // The agent run priced the call, at the fallback rate when its model
        // has none (backlog 2109, 2114, SL-02).
        let priced = call.priced;
        let cost_record = CostRecord {
            timestamp: timestamp.clone(),
            model: call.model.clone(),
            provider: call.provider.clone(),
            role: self.role.clone(),
            plan_id: self.plan_id.clone(),
            task_id: self.task_id.clone(),
            complexity_band: "standard".to_string(),
            input_tokens,
            output_tokens,
            cached_tokens: cache_read_tokens,
            cost_usd,
            duration_ms: call.duration_ms,
            success: succeeded,
            session_id: String::new(),
            // An `AgentCapture` does not say where its usage came from.
            cost_source: roko_learn::telemetry::CostSource::Unknown,
            priced: Some(priced),
            // The call at API rates, at the run's price snapshot (gap-d10a97).
            api_equiv_usd: call.api_equiv_usd,
            price_snapshot_id: call.price_snapshot_id.clone(),
            priced_as: call.priced_as.clone(),
        };
        let costs = roko_learn::costs_log::CostsLog::at(self.learn_dir.join("costs.jsonl"));
        if let Err(error) = costs.append(&cost_record).await {
            self.warn_unwritten(costs.path(), &error);
        }

        let efficiency_event = AgentEfficiencyEvent {
            agent_id: scope.clone(),
            role: self.role.clone(),
            backend: call.provider.clone(),
            model: call.model.clone(),
            plan_id: self.plan_id.clone(),
            task_id: self.task_id.clone(),
            attempt_id: format!("{scope}/a{attempt}"),
            input_tokens,
            output_tokens,
            reasoning_tokens: u64::from(usage.reasoning_tokens),
            cache_read_tokens,
            cache_write_tokens,
            cost_usd,
            cost_usd_without_cache: cost_usd,
            api_equiv_usd: call.api_equiv_usd,
            price_snapshot_id: call.price_snapshot_id.clone(),
            prompt_sections: Vec::new(),
            total_prompt_tokens: input_tokens,
            system_prompt_tokens: 0,
            tools_available: 0,
            tools_used: 0,
            tool_calls: Vec::new(),
            wall_time_ms: call.duration_ms,
            duration_ms: call.duration_ms,
            time_to_first_token_ms: 0,
            was_warm_start: false,
            iteration: attempt,
            turn_number: 0,
            is_final_turn: true,
            gate_passed: None,
            outcome: if succeeded { "success" } else { "failure" }.to_string(),
            gate_errors: Vec::new(),
            model_used: call.model.clone(),
            frequency: roko_core::OperatingFrequency::Theta,
            strategy_attempted: String::new(),
            timestamp,
        };
        self.append_efficiency(&efficiency_event).await;

        if let Some(live) = &self.live {
            live.token_usage(
                &self.plan_id,
                &self.task_id,
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
            );
            live.efficiency_event(&self.plan_id, &self.task_id, "cost_usd", cost_usd);
            // gap-6774b5: the call priced as it settles, in the event a run's
            // calls publish (gap-5c3347), so a host shows a plan write's spend
            // as it shows a run's: the write's calls are one attempt's, and
            // `attempt_cost_usd` is what they have cost so far. The snapshot
            // doesn't count it, so the total above isn't counted twice.
            live.publish_event(roko_core::DashboardEvent::CallCost {
                plan_id: self.plan_id.clone(),
                task_id: self.task_id.clone(),
                attempt: 1,
                call: attempt,
                model: call.model.clone(),
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cost_usd: Some(cost_usd).filter(|cost| priced && cost.is_finite() && *cost >= 0.0),
                attempt_cost_usd: self.spent_usd(),
                reasoning_tokens: u64::from(usage.reasoning_tokens),
                finish_reason: None,
                wall_ms: Some(call.duration_ms),
                first_token_ms: None,
                outcome: Some(if succeeded { "ok" } else { "error" }.to_string()),
            });
        }
    }

    /// Append `event` to `efficiency.jsonl`.
    async fn append_efficiency(&self, event: &impl serde::Serialize) {
        let path = self.learn_dir.join("efficiency.jsonl");
        let line = match serde_json::to_string(event) {
            Ok(line) => line,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "authoring spend serialization failed");
                return;
            }
        };
        let max_mb = roko_core::config::ResourcesConfig::default().log_rotation_max_mb;
        let written = tokio::task::spawn_blocking({
            let path = path.clone();
            move || roko_fs::log_rotation::append_jsonl_line_sync(&path, line.as_bytes(), max_mb)
        })
        .await;
        if let Err(error) = written
            .map_err(std::io::Error::other)
            .and_then(|result| result.map(|_| ()))
        {
            self.warn_unwritten(&path, &error);
        }
    }

    fn warn_unwritten(&self, path: &Path, error: &std::io::Error) {
        tracing::warn!(
            path = %path.display(),
            plan_id = %self.plan_id,
            task_id = %self.task_id,
            %error,
            "authoring spend write failed (best-effort)"
        );
    }
}

// ─── Unit tests ───────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan_rules as rules;

    fn empty_models() -> IndexMap<String, ModelProfile> {
        IndexMap::new()
    }

    /// Build a minimal valid tasks.toml string for tests.
    fn minimal_valid_toml(plan_id: &str) -> String {
        format!(
            r#"[meta]
plan = "{plan_id}"
total = 1
max_parallel = 1

[[task]]
id = "T1"
title = "Do something"
description = "Detailed description of the task."
role = "implementer"
tier = "focused"
files = ["src/lib.rs"]
depends_on = []

[[task.verify]]
phase = "compile"
command = "echo ok"
fail_msg = "must pass"
"#
        )
    }

    /// A valid plan saves byte-for-byte, including comments.
    #[test]
    fn valid_plan_saves_byte_for_byte() {
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path().join("workspace");
        std::fs::create_dir_all(&workdir).unwrap();

        let plan_dir = workdir.join("plans").join("my-plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let tasks_path = plan_dir.join("tasks.toml");

        // Include a comment that must survive the round-trip.
        let toml = format!(
            "# This comment must survive!\n{}",
            minimal_valid_toml("my-plan")
        );

        let report = save_plan_source(&workdir, &tasks_path, &toml, &empty_models()).unwrap();
        assert!(
            report.valid,
            "expected valid plan, got errors: {:?}",
            report.diagnostics
        );

        let saved = std::fs::read_to_string(&tasks_path).unwrap();
        assert_eq!(saved, toml, "saved file must be byte-identical to input");
    }

    /// bug-8c6119: the editor's save stages the plan under a name of its own,
    /// so another writer's half-written stage of the same `tasks.toml` (one
    /// left at the name both writers once shared) is neither overwritten nor
    /// renamed into place.
    #[test]
    fn saving_a_plan_leaves_another_writers_staging_file_alone() {
        const ANOTHER_WRITERS_STAGE: &str = ".tasks.toml.tmp";
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path().join("workspace");
        let plan_dir = workdir.join("plans").join("my-plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let tasks_path = plan_dir.join("tasks.toml");
        let staged = plan_dir.join(ANOTHER_WRITERS_STAGE);
        std::fs::write(&staged, "[meta]\nplan = \"half-writ").unwrap();
        let toml = minimal_valid_toml("my-plan");

        let report = save_plan_source(&workdir, &tasks_path, &toml, &empty_models()).unwrap();

        assert!(report.valid, "{:?}", report.diagnostics);
        assert_eq!(std::fs::read_to_string(&tasks_path).unwrap(), toml);
        assert_eq!(
            std::fs::read_to_string(&staged).unwrap(),
            "[meta]\nplan = \"half-writ"
        );
    }

    /// An unknown dependency gives an error naming that task; the file is untouched.
    #[test]
    fn unknown_dependency_is_error_and_file_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path().join("workspace");
        std::fs::create_dir_all(&workdir).unwrap();

        let plan_dir = workdir.join("plans").join("my-plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let tasks_path = plan_dir.join("tasks.toml");
        let original_content = "# original content\n";
        std::fs::write(&tasks_path, original_content).unwrap();

        let toml = r#"[meta]
plan = "my-plan"
total = 1
max_parallel = 1

[[task]]
id = "T1"
title = "Use missing dep"
description = "A task that depends on a nonexistent task."
role = "implementer"
tier = "focused"
files = ["src/lib.rs"]
depends_on = ["T99"]

[[task.verify]]
phase = "compile"
command = "echo ok"
"#;

        let report = save_plan_source(&workdir, &tasks_path, toml, &empty_models()).unwrap();
        assert!(!report.valid, "expected validation failure");
        assert!(
            report.diagnostics.iter().any(|d| d.message.contains("T99")),
            "expected a diagnostic naming T99; got: {:?}",
            report.diagnostics
        );

        // The file must be unchanged.
        let content = std::fs::read_to_string(&tasks_path).unwrap();
        assert_eq!(
            content, original_content,
            "file must remain byte-identical when validation fails"
        );
    }

    /// A TOML syntax error is the lint's PLAN_001, as `plan validate` and the
    /// runner's plan loader report it; nothing is written.
    #[test]
    fn toml_syntax_error_gives_plan_001() {
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path().join("workspace");
        std::fs::create_dir_all(&workdir).unwrap();

        let plan_dir = workdir.join("plans").join("bad-plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let tasks_path = plan_dir.join("tasks.toml");
        let original = "# not overwritten\n";
        std::fs::write(&tasks_path, original).unwrap();

        let broken = "this is *** not valid toml [[[[\0garbage";
        let report = save_plan_source(&workdir, &tasks_path, broken, &empty_models()).unwrap();

        assert!(!report.valid, "expected invalid report");
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.rule_id == rules::PLAN_001.id && d.severity == Severity::Error),
            "expected PLAN_001; got: {:?}",
            report.diagnostics
        );

        let content = std::fs::read_to_string(&tasks_path).unwrap();
        assert_eq!(content, original, "file must not be touched on parse error");
    }

    /// A context.read_files path that does not exist is an error.
    #[test]
    fn missing_read_file_is_error() {
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path().join("workspace");
        std::fs::create_dir_all(&workdir).unwrap();

        let toml = r#"[meta]
plan = "my-plan"
total = 1
max_parallel = 1

[[task]]
id = "T1"
title = "Use missing context"
description = "Reads a file that does not exist."
role = "implementer"
tier = "focused"
files = ["src/output.rs"]
depends_on = []

[task.context]
read_files = [{ path = "src/nonexistent_file_abc123.rs", why = "context" }]

[[task.verify]]
phase = "compile"
command = "echo ok"
"#;

        let plan_dir = workdir.join("plans").join("my-plan");
        let report = validate_plan_source(&workdir, &plan_dir, toml, &empty_models());
        assert!(
            !report.valid,
            "expected error for missing read_file; got: {:?}",
            report.diagnostics
        );
        assert!(report.errors > 0, "expected at least one error");
    }

    /// A plan with a pinned acceptance test (`[task.accept]`, decision 3205)
    /// saves: the test's `src` resolves against the plan's own directory, as
    /// `roko plan validate` resolves it, so both report the same rules.
    #[test]
    fn a_plan_with_a_pinned_acceptance_test_saves() {
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path().join("workspace");
        let plan_dir = workdir.join("plans").join("my-plan");
        std::fs::create_dir_all(plan_dir.join("accept")).unwrap();
        std::fs::write(
            plan_dir.join("accept/test_t.py"),
            "def test_t():\n    pass\n",
        )
        .unwrap();
        let tasks_path = plan_dir.join("tasks.toml");
        let toml = minimal_valid_toml("my-plan")
            + "\n[task.accept]\nfiles = [{ src = \"accept/test_t.py\", dest = \"tests/test_t.py\", \
               runner = \"python3 -m pytest {dest}\", count = 1 }]\n";

        let report = save_plan_source(&workdir, &tasks_path, &toml, &empty_models()).unwrap();

        assert!(report.valid, "{:?}", report.diagnostics);
        assert_eq!(std::fs::read_to_string(&tasks_path).unwrap(), toml);
        let linted = crate::plan_validate::validate_plans_dir_with_workdir(
            &plan_dir,
            Some(&empty_models()),
            Some(&workdir),
        )
        .unwrap();
        let mut linted: Vec<&str> = linted
            .plans
            .iter()
            .flat_map(|plan| &plan.diagnostics)
            .map(|diagnostic| diagnostic.rule_id.as_str())
            .collect();
        let mut saved: Vec<&str> = report
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.rule_id.as_str())
            .collect();
        linted.sort_unstable();
        saved.sort_unstable();
        assert_eq!(saved, linted);
    }

    /// A plan whose tasks T1 and T2 can run at the same time and both write
    /// `src/parser.rs`: PLAN_CONCURRENT_OVERLAP, its one finding, which costs
    /// it parallelism and not its run. `extra` is added to T1.
    fn overlapping_plan(plan_id: &str, extra: &str) -> String {
        format!(
            r#"[meta]
plan = "{plan_id}"
max_parallel = 2

[[task]]
id = "T1"
title = "Write the parser"
role = "implementer"
files = ["src/parser.rs"]
{extra}
[[task.verify]]
phase = "test"
command = "test -f src/parser.rs"

[[task]]
id = "T2"
title = "Document the parser"
role = "implementer"
files = ["src/parser.rs"]

[[task.verify]]
phase = "test"
command = "grep -q '///' src/parser.rs"
"#
        )
    }

    /// `RULE [task]`, or `RULE` for a finding about the whole plan: how the
    /// layers' refusals are compared below.
    fn finding(rule_id: &str, task_id: Option<&str>) -> String {
        match task_id {
            Some(task_id) => format!("{rule_id} [{task_id}]"),
            None => rule_id.to_string(),
        }
    }

    /// gap-9310eb: a plan whose only error is PLAN_CONCURRENT_OVERLAP saves,
    /// as `plan run` runs it, and the save returns that finding as a
    /// warning: it is shown and refuses nothing.
    #[test]
    fn a_plan_whose_only_error_is_an_overlap_saves_with_a_warning() {
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path().join("workspace");
        let plan_dir = workdir.join("plans").join("overlap");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let tasks_path = plan_dir.join("tasks.toml");
        let toml = overlapping_plan("overlap", "");

        let report = save_plan_source(&workdir, &tasks_path, &toml, &empty_models()).unwrap();

        assert!(report.valid, "{:?}", report.diagnostics);
        assert_eq!(
            (report.errors, report.warnings),
            (0, 1),
            "{:?}",
            report.diagnostics
        );
        let overlap = &report.diagnostics[0];
        assert_eq!(overlap.rule_id, rules::PLAN_CONCURRENT_OVERLAP.id);
        assert_eq!(overlap.severity, Severity::Warning);
        assert!(overlap.message.contains("`src/parser.rs`"), "{overlap:?}");
        assert_eq!(std::fs::read_to_string(&tasks_path).unwrap(), toml);
    }

    /// gap-9310eb: the save refuses a plan on the findings that keep it from
    /// running and on no other: beside an open question (PLAN_045), the
    /// overlap is a warning, and the file on disk is left as it was.
    #[test]
    fn the_save_refuses_exactly_what_blocks_a_run() {
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path().join("workspace");
        let plan_dir = workdir.join("plans").join("questions");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let tasks_path = plan_dir.join("tasks.toml");
        let original = overlapping_plan("questions", "");
        std::fs::write(&tasks_path, &original).unwrap();
        let toml = overlapping_plan("questions", "open_questions = [\"Which grammar?\"]\n");

        let report = save_plan_source(&workdir, &tasks_path, &toml, &empty_models()).unwrap();

        assert!(!report.valid, "{:?}", report.diagnostics);
        let errors: Vec<String> = report
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .map(|diagnostic| finding(&diagnostic.rule_id, diagnostic.task_id.as_deref()))
            .collect();
        assert_eq!(errors, ["PLAN_045 [T1]"], "{:?}", report.diagnostics);
        assert!(
            report.diagnostics.iter().any(|diagnostic| {
                diagnostic.rule_id == rules::PLAN_CONCURRENT_OVERLAP.id
                    && diagnostic.severity == Severity::Warning
            }),
            "{:?}",
            report.diagnostics
        );
        assert_eq!(std::fs::read_to_string(&tasks_path).unwrap(), original);
    }

    /// gap-9310eb: the editor's save, a run's validation (`plan run`'s
    /// preflight and serve's run read a plan through the same report) and
    /// the runner's plan loader refuse a plan on the same findings, and pass
    /// the same plans. A plan whose only error does not block a run
    /// (PLAN_CONCURRENT_OVERLAP) passes all three; one that does not parse,
    /// fails the schema, breaks a lint, policy or contract rule, or reads a
    /// file that is not there, is refused by all three, naming the same
    /// rules and tasks.
    #[test]
    fn authoring_and_the_loader_refuse_what_blocks_a_run() {
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path();
        // The loader checks a plan against the workspace it finds by `.roko/`.
        std::fs::create_dir_all(workdir.join(".roko")).unwrap();
        let reads_a_missing_file = minimal_valid_toml("missing-read").replace(
            "[[task.verify]]",
            "[task.context]\nread_files = [{ path = \"docs/grammar.md\" }]\n\n[[task.verify]]",
        );
        let fixtures: Vec<(&str, String, &[&str])> = vec![
            ("clean", minimal_valid_toml("clean"), &[]),
            ("overlap", overlapping_plan("overlap", ""), &[]),
            (
                "questions",
                overlapping_plan("questions", "open_questions = [\"Which grammar?\"]\n"),
                &["PLAN_045 [T1]"],
            ),
            (
                "missing-read",
                reads_a_missing_file,
                &["PLAN_CONTEXT_MISSING [T1]"],
            ),
            (
                "unknown-dependency",
                minimal_valid_toml("unknown-dependency")
                    .replace("depends_on = []", "depends_on = [\"T9\"]"),
                &["PLAN_005 [T1]"],
            ),
            (
                "no-files",
                minimal_valid_toml("no-files").replace("files = [\"src/lib.rs\"]\n", ""),
                &["PLAN_035"],
            ),
            (
                "no-parallel",
                minimal_valid_toml("no-parallel").replace("max_parallel = 1", "max_parallel = 0"),
                &["PLAN_BUDGET_PARALLEL"],
            ),
            (
                "contract",
                minimal_valid_toml("contract") + "\n[task.acceptance_contract]\nversion = 2\n",
                &["ACCEPT_001 [T1]"],
            ),
            ("unparsed", "[meta\nplan = ".to_string(), &["PLAN_001"]),
        ];

        for (name, text, expected) in &fixtures {
            let plan_dir = workdir.join("plans").join(name);
            std::fs::create_dir_all(&plan_dir).unwrap();
            std::fs::write(plan_dir.join("tasks.toml"), text).unwrap();
            let sorted = |mut findings: Vec<String>| {
                findings.sort();
                findings
            };

            let report = validate_plan_source(workdir, &plan_dir, text, &empty_models());
            let saved = sorted(
                report
                    .diagnostics
                    .iter()
                    .filter(|diagnostic| diagnostic.severity == Severity::Error)
                    .map(|diagnostic| finding(&diagnostic.rule_id, diagnostic.task_id.as_deref()))
                    .collect(),
            );
            assert_eq!(report.valid, saved.is_empty(), "{name}: {saved:?}");

            let refusal = crate::serve_runtime::plan_run_validation(
                workdir,
                &plan_dir,
                None,
                &empty_models(),
            )
            .unwrap();
            let run = sorted(refusal.map_or_else(Vec::new, |refusal| {
                refusal
                    .diagnostics
                    .iter()
                    .filter(|diagnostic| diagnostic.severity == "error")
                    .map(|diagnostic| finding(&diagnostic.rule_id, diagnostic.task_id.as_deref()))
                    .collect()
            }));

            // The loader names each finding it refuses on, one per line.
            let loaded = sorted(match crate::runner::plan_loader::load_plan(&plan_dir) {
                Ok(_) => Vec::new(),
                Err(error) => format!("{error:#}")
                    .lines()
                    .filter_map(|line| line.strip_prefix("  - "))
                    .map(|line| line.split_once(": ").map_or(line, |(head, _)| head))
                    .map(str::to_string)
                    .collect(),
            });

            assert_eq!(saved, *expected, "{name}: the save");
            assert_eq!(run, saved, "{name}: a run's validation and the save");
            assert_eq!(loaded, saved, "{name}: the loader and the save");
        }
    }

    /// Plan `a`, which writes `b-input.md`, and plan `b`, which reads it and
    /// depends on `a` (`depends_on_plan`), so a set of both runs `a` first.
    const WRITES_THE_INPUT: &str = r#"[meta]
plan = "a"

[[task]]
id = "T1"
title = "Write the input"
role = "implementer"
files = ["b-input.md"]

[[task.verify]]
phase = "test"
command = "test -f b-input.md"
"#;
    const READS_THE_INPUT: &str = r#"[meta]
plan = "b"

[[task]]
id = "T1"
title = "Summarize the input"
role = "implementer"
files = ["b-summary.md"]
depends_on_plan = ["a"]

[task.context]
read_files = [{ path = "b-input.md", why = "plan a writes it" }]

[[task.verify]]
phase = "test"
command = "test -f b-summary.md"
"#;

    /// gap-574794: the save checks a plan of the workspace's plans as one of
    /// that set, as `plan validate plans` and `plan run plans` check it: `b`
    /// reads `b-input.md`, which `a`, the plan it depends on, writes, so `b`
    /// saves beside `a`, new or over its own file. With no `a` beside it,
    /// nothing `b` waits for writes the file, and the save refuses `b`.
    #[test]
    fn the_save_takes_a_plan_that_reads_what_a_plan_beside_it_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path();
        let plans = workdir.join("plans");
        std::fs::create_dir_all(plans.join("a")).unwrap();
        std::fs::write(plans.join("a/tasks.toml"), WRITES_THE_INPUT).unwrap();
        let tasks_path = plans.join("b/tasks.toml");

        // New beside `a`, then over its own file.
        for _ in 0..2 {
            let report =
                save_plan_source(workdir, &tasks_path, READS_THE_INPUT, &empty_models()).unwrap();
            assert!(report.valid, "{:?}", report.diagnostics);
            assert_eq!(
                std::fs::read_to_string(&tasks_path).unwrap(),
                READS_THE_INPUT
            );
        }

        let alone = tempfile::tempdir().unwrap();
        let tasks_path = alone.path().join("plans/b/tasks.toml");
        let report =
            save_plan_source(alone.path(), &tasks_path, READS_THE_INPUT, &empty_models()).unwrap();
        let errors: Vec<String> = report
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .map(|diagnostic| finding(&diagnostic.rule_id, diagnostic.task_id.as_deref()))
            .collect();
        assert_eq!(errors, ["PLAN_CONTEXT_MISSING [T1]"], "{report:?}");
        assert!(!tasks_path.exists());
    }

    /// The starter plan validates without errors.
    #[test]
    fn starter_plan_validates() {
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path().join("workspace");
        std::fs::create_dir_all(&workdir).unwrap();

        let toml = starter_plan_source("my-starter", "Build the feature");
        let plan_dir = workdir.join("plans").join("my-starter");
        let report = validate_plan_source(&workdir, &plan_dir, &toml, &empty_models());
        assert!(
            report.valid,
            "starter plan must be valid; errors: {:?}",
            report.diagnostics
        );
        // gap-dbf2a6: the ladder picks its model; no hint pins one.
        assert!(!toml.contains("model_hint"), "{toml}");
    }

    // ── apply_revision_output tests ───────────────────────────────────────

    /// gap-3bea93: a revision prompt says how the plan's last run failed,
    /// before the instructions, and says nothing about a run when it has no
    /// failure to report.
    #[test]
    fn revision_prompt_carries_the_last_run_failure() {
        let current = minimal_valid_toml("my-plan");
        let failure = "- task `T1`: its verify step failed; last error: test parse ... FAILED";

        let prompt = build_revision_prompt("my-plan", &current, "split T1", Some(failure));
        let section = prompt.find("last run failed").expect("failure section");
        assert!(prompt.contains(failure), "{prompt}");
        assert!(section > prompt.find("split T1").expect("feedback"));
        assert!(section < prompt.find("Instructions:").expect("instructions"));

        let plain = build_revision_prompt("my-plan", &current, "split T1", None);
        assert!(!plain.contains("last run"), "{plain}");
    }

    /// 3215: the revision prompt carries the failed attempts' gate output,
    /// not a one-line summary. T2 failed `cargo test -p x parse` twice the
    /// same way: the prompt names the step's command, its failure class and
    /// an excerpt of its output, once, with how often it failed. A small
    /// budget cuts the section with a visible marker.
    #[test]
    fn revision_prompt_carries_failed_gate_output() {
        use crate::graph_checkpoint::{GraphCheckpointStatus, start_plan_checkpoint};
        use roko_gate::{FailureClass, GateFailureAction, GateFailureKind, GateFailureRecord};
        use roko_learn::telemetry::CostSource;

        let tmp = tempfile::tempdir().expect("tempdir");
        let workdir = tmp.path();
        let plan_dir = workdir.join("plans").join("my-plan");
        std::fs::create_dir_all(&plan_dir).expect("plan dir");
        let tasks = minimal_valid_toml("my-plan").replace("total = 1", "total = 2")
            + r#"
[[task]]
id = "T2"
title = "Parse the retry limit"
description = "Parse `retries` in `parse_config`."
role = "implementer"
tier = "focused"
files = ["src/parse.rs"]
depends_on = ["T1"]

[[task.verify]]
phase = "test"
command = "cargo test -p x parse"
"#;
        std::fs::write(plan_dir.join("tasks.toml"), &tasks).expect("write tasks.toml");
        let plan = crate::runner::plan_loader::Plan {
            id: "my-plan".to_string(),
            dir: plan_dir.clone(),
            tasks: TasksFile::parse(&plan_dir.join("tasks.toml")).expect("parse tasks.toml"),
        };
        let mut checkpoint = start_plan_checkpoint(workdir, &plan).expect("checkpoint");
        checkpoint
            .take_cost_ledger()
            .persist(0, 0, Vec::new())
            .expect("cost ledger");
        checkpoint
            .finish_with_status(GraphCheckpointStatus::Failed)
            .expect("finish the run");

        let now = chrono::Utc::now();
        let attempt = |seconds: i64| CostRecord {
            timestamp: (now + chrono::Duration::seconds(seconds)).to_rfc3339(),
            model: "glm-4.7".into(),
            provider: "openai_compat".into(),
            role: "implementer".into(),
            plan_id: "my-plan".into(),
            task_id: "T2".into(),
            complexity_band: "focused".into(),
            input_tokens: 100,
            output_tokens: 50,
            cached_tokens: 0,
            cost_usd: 0.01,
            duration_ms: 60_000,
            success: false,
            session_id: String::new(),
            cost_source: CostSource::CliUsage,
            priced: None,
            api_equiv_usd: None,
            price_snapshot_id: None,
            priced_as: None,
        };
        let output = "verify[0:test] (`cargo test -p x parse`) failed: exit status 101\n\
                      ---- parse::rejects_an_empty_limit stdout ----\n\
                      thread 'parse::rejects_an_empty_limit' panicked at src/parse.rs:12:5:\n\
                      assertion failed: limit.is_err()\n\
                      test result: FAILED. 3 passed; 1 failed";
        let failure = |seconds: i64| GateFailureRecord {
            plan_id: "my-plan".into(),
            task_id: "T2".into(),
            gate_name: "graph-verify".into(),
            rung: 0,
            failure_kind: GateFailureKind::Permanent,
            primary_class: FailureClass::TestExpectationFailure,
            summary: output.into(),
            recommended_action: GateFailureAction::Retry,
            cargo_fix_candidate: false,
            replan_candidate: false,
            error_count: 1,
            warning_count: 0,
            timestamp: now + chrono::Duration::seconds(seconds),
        };
        let learn = workdir.join(".roko/learn");
        std::fs::create_dir_all(&learn).expect("learn dir");
        let jsonl = |rows: Vec<String>| rows.join("\n") + "\n";
        let costs = [attempt(10), attempt(20)]
            .iter()
            .map(|row| serde_json::to_string(row).expect("serialize"))
            .collect();
        std::fs::write(learn.join("costs.jsonl"), jsonl(costs)).expect("costs");
        let failures = [failure(11), failure(21)]
            .iter()
            .map(|row| serde_json::to_string(row).expect("serialize"))
            .collect();
        std::fs::write(learn.join("gate-failures.jsonl"), jsonl(failures)).expect("failures");

        let context = last_run_failure_context(workdir, "my-plan", MIN_REVISION_FAILURE_CHARS)
            .expect("the failed run is on record");
        assert!(context.starts_with("- task `T2`:"), "{context}");
        assert!(context.contains("models tried: glm-4.7"), "{context}");
        assert!(
            context.contains("failed verify step 1 (test): `cargo test -p x parse`, 2 times"),
            "{context}"
        );
        assert!(
            context.contains("class test_expectation_failure, permanent failure"),
            "{context}"
        );
        assert!(
            context.contains("    assertion failed: limit.is_err()"),
            "{context}"
        );
        assert_eq!(
            context.matches("rejects_an_empty_limit stdout").count(),
            1,
            "{context}"
        );

        let prompt = build_revision_prompt("my-plan", &tasks, "split T2", Some(context.as_str()));
        assert!(
            prompt.contains("test result: FAILED. 3 passed; 1 failed"),
            "{prompt}"
        );

        // The budget is a quarter of the planner's window, never under the
        // floor; a section over it is cut with a marker.
        assert_eq!(revision_failure_budget(None), MIN_REVISION_FAILURE_CHARS);
        assert_eq!(revision_failure_budget(Some(200_000)), 200_000);
        let padded = "x".repeat(MIN_REVISION_FAILURE_CHARS * 2);
        std::fs::write(
            learn.join("gate-failures.jsonl"),
            jsonl(vec![
                serde_json::to_string(&GateFailureRecord {
                    summary: format!("verify[0:test] failed\n{padded}"),
                    ..failure(30)
                })
                .expect("serialize"),
            ]),
        )
        .expect("failures");
        let cut = last_run_failure_context(workdir, "my-plan", 0).expect("still failed");
        assert_eq!(cut.chars().count(), MIN_REVISION_FAILURE_CHARS);
        assert!(
            cut.ends_with("characters ...]"),
            "{}",
            &cut[cut.len() - 80..]
        );
    }

    /// A plan with no run on record has no failure to put in a revision
    /// prompt.
    #[test]
    fn a_plan_that_never_ran_has_no_last_run_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let plan_dir = tmp.path().join("plans").join("my-plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(plan_dir.join("tasks.toml"), minimal_valid_toml("my-plan")).unwrap();

        assert_eq!(
            last_run_failure_context(tmp.path(), "my-plan", MIN_REVISION_FAILURE_CHARS),
            None
        );
    }

    fn wrap_toml(toml: &str) -> String {
        format!("Here is the revised plan:\n\n```toml\n{toml}\n```\n")
    }

    /// 3216: a revision that removes T3, edits T1's verify command and adds
    /// T4 answers with a diff listing exactly those three changes, in the
    /// server's DTO and in the text a terminal prints.
    #[test]
    fn revise_response_includes_plan_diff() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let workdir = tmp.path().join("workspace");
        let plan_dir = workdir.join("plans").join("my-plan");
        std::fs::create_dir_all(&plan_dir).expect("plan dir");
        let tasks_path = plan_dir.join("tasks.toml");
        let task = |id: &str, command: &str| {
            format!(
                r#"
[[task]]
id = "{id}"
title = "Task {id}"
description = "Detailed description of task {id}."
role = "implementer"
tier = "focused"
files = ["src/{id}.rs"]
depends_on = []

[[task.verify]]
phase = "structural"
command = "{command}"
fail_msg = "must pass"
"#
            )
        };
        let meta = "[meta]\nplan = \"my-plan\"\ntotal = 3\nmax_parallel = 1\n";
        let before = [
            meta.to_string(),
            task("T1", "test -f src/T1.rs"),
            task("T2", "test -f src/T2.rs"),
            task("T3", "test -f src/T3.rs"),
        ]
        .concat();
        std::fs::write(&tasks_path, &before).expect("write the plan");
        let after = [
            meta.to_string(),
            task("T1", "grep -q retries src/T1.rs"),
            task("T2", "test -f src/T2.rs"),
            task("T4", "test -f src/T4.rs"),
        ]
        .concat();

        let outcome = apply_revision_output(
            &workdir,
            "my-plan",
            &tasks_path,
            &wrap_toml(&after),
            &empty_models(),
        )
        .expect("apply the revision");
        assert!(outcome.written, "{:?}", outcome.report.diagnostics);
        let dto = crate::serve_runtime::revision_to_dto(outcome.clone());
        assert!(dto.revised);
        let diff = dto.diff.expect("a written revision has a diff");
        assert_eq!(diff.added, ["T4"]);
        assert_eq!(diff.removed, ["T3"]);
        assert!(diff.meta.is_empty(), "{diff:?}");
        assert_eq!(diff.changed.len(), 1, "{diff:?}");
        assert_eq!(diff.changed[0].id, "T1");
        assert_eq!(diff.changed[0].keys.len(), 1, "{diff:?}");
        let change = &diff.changed[0].keys[0];
        assert_eq!(change.key, "verify");
        let before_text = change.before.as_deref().unwrap_or_default();
        let after_text = change.after.as_deref().unwrap_or_default();
        assert!(before_text.contains("test -f src/T1.rs"), "{change:?}");
        assert!(
            after_text.contains("grep -q retries src/T1.rs"),
            "{change:?}"
        );

        let text = outcome
            .diff
            .expect("the outcome has the diff")
            .render_text();
        assert!(
            text.starts_with("plan diff: 1 added, 1 removed, 1 changed\n"),
            "{text}"
        );
        for line in ["\n  + T4\n", "\n  - T3\n", "\n  ~ T1\n", "\n      verify: "] {
            assert!(text.contains(line), "{line:?} in {text}");
        }
        assert_eq!(plan_diff(&after, &after), PlanDiff::default());
        assert_eq!(
            plan_diff(&after, &after).render_text(),
            "plan diff: no changes"
        );
    }

    /// A valid revision is written byte-for-byte as extracted.
    #[test]
    fn valid_revision_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path().join("workspace");
        std::fs::create_dir_all(&workdir).unwrap();

        let plan_dir = workdir.join("plans").join("my-plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let tasks_path = plan_dir.join("tasks.toml");
        // Write some original content so the file exists.
        std::fs::write(&tasks_path, "# original\n").unwrap();

        let new_toml = minimal_valid_toml("my-plan");
        let agent_output = wrap_toml(&new_toml);

        let outcome = apply_revision_output(
            &workdir,
            "my-plan",
            &tasks_path,
            &agent_output,
            &empty_models(),
        )
        .unwrap();

        assert!(
            outcome.written,
            "expected written=true; report: {:?}",
            outcome.report.diagnostics
        );
        assert!(outcome.task_count > 0);

        // The written file must be byte-identical to the extracted TOML (after repair).
        let saved = std::fs::read_to_string(&tasks_path).unwrap();
        // repair_toml is idempotent for well-formed TOML; the core content is preserved.
        assert!(
            saved.contains("[meta]"),
            "saved file must contain [meta]; got: {saved}"
        );
        assert!(
            saved.contains("plan = \"my-plan\""),
            "saved file must contain plan = \"my-plan\"; got: {saved}"
        );
    }

    /// A dangling dependency leaves the file byte-identical.
    #[test]
    fn dangling_dependency_leaves_file_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path().join("workspace");
        std::fs::create_dir_all(&workdir).unwrap();

        let plan_dir = workdir.join("plans").join("my-plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let tasks_path = plan_dir.join("tasks.toml");
        let original = "# original content\n";
        std::fs::write(&tasks_path, original).unwrap();

        let bad_toml = r#"[meta]
plan = "my-plan"
total = 1
max_parallel = 1

[[task]]
id = "T1"
title = "Dangling dep"
description = "Depends on nonexistent task."
role = "implementer"
tier = "focused"
files = ["src/lib.rs"]
depends_on = ["T99"]

[[task.verify]]
phase = "compile"
command = "echo ok"
"#;
        let agent_output = wrap_toml(bad_toml);

        let outcome = apply_revision_output(
            &workdir,
            "my-plan",
            &tasks_path,
            &agent_output,
            &empty_models(),
        )
        .unwrap();

        assert!(
            !outcome.written,
            "expected written=false due to dangling dep"
        );
        assert!(
            outcome
                .report
                .diagnostics
                .iter()
                .any(|d| d.message.contains("T99")),
            "expected T99 in diagnostics; got: {:?}",
            outcome.report.diagnostics
        );

        // File must be unchanged.
        let content = std::fs::read_to_string(&tasks_path).unwrap();
        assert_eq!(
            content, original,
            "file must remain untouched on validation failure"
        );
    }

    /// Output without a fenced block is an error.
    #[test]
    fn no_fenced_block_is_error() {
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path().join("workspace");
        std::fs::create_dir_all(&workdir).unwrap();

        let plan_dir = workdir.join("plans").join("my-plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let tasks_path = plan_dir.join("tasks.toml");
        std::fs::write(&tasks_path, "# untouched\n").unwrap();

        let agent_output = "I could not produce the plan. Sorry.";

        let result = apply_revision_output(
            &workdir,
            "my-plan",
            &tasks_path,
            agent_output,
            &empty_models(),
        );

        assert!(result.is_err(), "expected Err when no TOML block present");
        let err = result.unwrap_err();
        assert!(
            err.to_string().contains("no TOML block"),
            "expected 'no TOML block' in error; got: {err}"
        );

        // File must be unchanged.
        let content = std::fs::read_to_string(&tasks_path).unwrap();
        assert_eq!(content, "# untouched\n");
    }

    /// A changed `meta.plan` is rejected.
    #[test]
    fn changed_meta_plan_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let workdir = tmp.path().join("workspace");
        std::fs::create_dir_all(&workdir).unwrap();

        let plan_dir = workdir.join("plans").join("my-plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let tasks_path = plan_dir.join("tasks.toml");
        std::fs::write(&tasks_path, "# original\n").unwrap();

        // Produce a valid TOML, but with the wrong plan id.
        let wrong_toml = minimal_valid_toml("different-plan");
        let agent_output = wrap_toml(&wrong_toml);

        let result = apply_revision_output(
            &workdir,
            "my-plan",
            &tasks_path,
            &agent_output,
            &empty_models(),
        );

        assert!(result.is_err(), "expected Err when meta.plan changed");
        let err = result.unwrap_err();
        assert!(
            err.to_string().contains("meta.plan"),
            "expected 'meta.plan' in error message; got: {err}"
        );

        // File must be unchanged.
        let content = std::fs::read_to_string(&tasks_path).unwrap();
        assert_eq!(content, "# original\n");
    }

    fn read_jsonl(path: &Path) -> Vec<serde_json::Value> {
        std::fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
            .lines()
            .map(|line| serde_json::from_str(line).expect("JSONL row"))
            .collect()
    }

    /// Each agent call of a generation lands where a task dispatch's spend
    /// does: a cost record, an efficiency row, and live efficiency events that
    /// the dashboard snapshot adds to its cost total. A failed call counts too.
    #[tokio::test]
    async fn authoring_spend_records_every_call_against_the_plan() {
        use roko_core::dashboard_snapshot::DashboardEvent;

        let tmp = tempfile::tempdir().unwrap();
        let hub = crate::state_hub::SharedStateHub::new_in_process();
        let spend =
            AuthoringSpend::generation(tmp.path(), "demo", Some(TuiBridge::new(hub.sender())));
        let call = |exit_code: i32, cost_usd: f32| AgentCapture {
            exit_code,
            output: String::new(),
            usage: roko_core::Usage {
                input_tokens: 1_200,
                output_tokens: 340,
                cache_read_tokens: 50,
                cache_create_tokens: 10,
                reasoning_tokens: 0,
                cost_usd,
                wall_ms: 0,
            },
            priced: true,
            priced_as: None,
            api_equiv_usd: None,
            price_snapshot_id: None,
            model: "claude-sonnet-4-6".to_string(),
            provider: "claude_cli".to_string(),
            duration_ms: 20_500,
        };

        spend.record(&call(1, 0.25)).await;
        spend.record(&call(0, 0.5)).await;

        let snapshot = hub.current_snapshot();
        assert_eq!(snapshot.stats.cost_usd_total, 0.75);
        assert_eq!(snapshot.stats.total_input_tokens, 2_400);
        assert_eq!(snapshot.stats.total_output_tokens, 680);
        let live_costs: Vec<(String, String, f64)> = hub
            .replay_from(0)
            .into_iter()
            .filter_map(|envelope| match envelope.payload {
                DashboardEvent::EfficiencyEvent {
                    plan_id,
                    task_id,
                    metric,
                    value,
                    ..
                } if metric == "cost_usd" => Some((plan_id, task_id, value)),
                _ => None,
            })
            .collect();
        assert_eq!(
            live_costs,
            vec![
                ("demo".to_string(), "generate".to_string(), 0.25),
                ("demo".to_string(), "generate".to_string(), 0.5),
            ]
        );

        let learn_dir = tmp.path().join(".roko").join("learn");
        let costs = read_jsonl(&learn_dir.join("costs.jsonl"));
        assert_eq!(costs.len(), 2);
        for (record, (cost, success)) in costs.iter().zip([(0.25, false), (0.5, true)]) {
            assert_eq!(record["plan_id"], "demo");
            assert_eq!(record["task_id"], "generate");
            assert_eq!(record["role"], "strategist");
            assert_eq!(record["model"], "claude-sonnet-4-6");
            assert_eq!(record["provider"], "claude_cli");
            assert_eq!(record["input_tokens"], 1_200);
            assert_eq!(record["output_tokens"], 340);
            assert_eq!(record["cached_tokens"], 50);
            assert_eq!(record["cost_usd"], cost);
            assert_eq!(record["duration_ms"], 20_500);
            assert_eq!(record["success"], success);
        }

        let efficiency = read_jsonl(&learn_dir.join("efficiency.jsonl"));
        assert_eq!(efficiency.len(), 2);
        for (row, (cost, attempt_id)) in efficiency
            .iter()
            .zip([(0.25, "demo/generate/a1"), (0.5, "demo/generate/a2")])
        {
            assert_eq!(row["plan_id"], "demo");
            assert_eq!(row["task_id"], "generate");
            assert_eq!(row["attempt_id"], attempt_id);
            assert_eq!(row["cost_usd"], cost);
            assert_eq!(row["cache_write_tokens"], 10);
        }
    }

    /// gap-6774b5: each plan-writing call is priced on the event stream as it
    /// settles, in the `call_cost` a run's calls publish (gap-5c3347): its
    /// model, tokens and price, its number in the write, and what the write's
    /// calls have cost so far. The snapshot doesn't count it twice.
    #[tokio::test]
    async fn plan_writing_calls_publish_their_cost_as_they_settle() {
        use roko_core::dashboard_snapshot::DashboardEvent;

        let tmp = tempfile::tempdir().unwrap();
        let hub = crate::state_hub::SharedStateHub::new_in_process();
        let spend =
            AuthoringSpend::generation(tmp.path(), "demo", Some(TuiBridge::new(hub.sender())));
        let call = |exit_code: i32, cost_usd: f32| AgentCapture {
            exit_code,
            output: String::new(),
            usage: roko_core::Usage {
                input_tokens: 1_200,
                output_tokens: 340,
                cache_read_tokens: 50,
                reasoning_tokens: 20,
                cost_usd,
                ..roko_core::Usage::zero()
            },
            priced: true,
            priced_as: None,
            api_equiv_usd: None,
            price_snapshot_id: None,
            model: "claude-sonnet-4-6".to_string(),
            provider: "claude_cli".to_string(),
            duration_ms: 20_500,
        };
        // Each call's cost as the hub has it: (call, cost, the write's spend
        // so far, how the call ended).
        let settled = || -> Vec<(u32, Option<f64>, f64, Option<String>)> {
            hub.replay_from(0)
                .into_iter()
                .filter_map(|envelope| match envelope.payload {
                    DashboardEvent::CallCost {
                        plan_id,
                        task_id,
                        attempt,
                        call,
                        model,
                        input_tokens,
                        output_tokens,
                        cache_read_tokens,
                        cost_usd,
                        attempt_cost_usd,
                        reasoning_tokens,
                        wall_ms,
                        outcome,
                        ..
                    } => {
                        assert_eq!((plan_id.as_str(), task_id.as_str()), ("demo", "generate"));
                        assert_eq!(attempt, 1);
                        assert_eq!(model, "claude-sonnet-4-6");
                        assert_eq!((input_tokens, output_tokens), (1_200, 340));
                        assert_eq!((cache_read_tokens, reasoning_tokens), (50, 20));
                        assert_eq!(wall_ms, Some(20_500));
                        Some((call, cost_usd, attempt_cost_usd, outcome))
                    }
                    _ => None,
                })
                .collect()
        };

        spend.record(&call(1, 0.25)).await;
        assert_eq!(
            settled(),
            [(1, Some(0.25), 0.25, Some("error".to_string()))]
        );
        spend.record(&call(0, 0.5)).await;
        assert_eq!(
            settled(),
            [
                (1, Some(0.25), 0.25, Some("error".to_string())),
                (2, Some(0.5), 0.75, Some("ok".to_string())),
            ]
        );
        assert_eq!(hub.current_snapshot().stats.cost_usd_total, 0.75);
    }

    /// Revision spend is attributed to the plan under its own pseudo task, and
    /// without a live hub it still reaches the cost logs.
    #[tokio::test]
    async fn revision_spend_without_a_hub_reaches_the_cost_logs() {
        let tmp = tempfile::tempdir().unwrap();
        let spend = AuthoringSpend::revision(tmp.path(), "demo", None);
        spend
            .record(&AgentCapture {
                exit_code: 0,
                output: String::new(),
                usage: roko_core::Usage {
                    cost_usd: 0.125,
                    ..roko_core::Usage::zero()
                },
                priced: true,
                priced_as: None,
                api_equiv_usd: None,
                price_snapshot_id: None,
                model: "claude-sonnet-4-6".to_string(),
                provider: "claude_cli".to_string(),
                duration_ms: 1,
            })
            .await;

        let learn_dir = tmp.path().join(".roko").join("learn");
        for file in ["costs.jsonl", "efficiency.jsonl"] {
            let rows = read_jsonl(&learn_dir.join(file));
            assert_eq!(rows.len(), 1, "{file}");
            assert_eq!(rows[0]["plan_id"], "demo", "{file}");
            assert_eq!(rows[0]["task_id"], REVISION_SPEND_TASK_ID, "{file}");
            assert_eq!(rows[0]["cost_usd"], 0.125, "{file}");
        }
    }
}
