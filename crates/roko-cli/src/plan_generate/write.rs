//! Phase 5 of plan generation: the plan written, and checked as written.
//!
//! [`write_plan`] writes the chosen plan's tasks.toml (a regeneration keeps
//! each unchanged done task done, bug-1861d8), its plan.md (the planner's, or
//! an overview of its tasks, gap-11d870, either one saying what roko changed
//! in the draft, gap-0fb7d9) and its planner-written acceptance tests (3221).
//! [`no_plan_written`] says why no draft validated (bug-16b798) and where the
//! rejected drafts are (bug-f0d60c). [`check_written`] validates the plan
//! this generation wrote, not the whole plans root (bug-2d06bf), and lists
//! why it cannot run (bug-7a08a8).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow};
use roko_core::io::atomic_write_bytes;

use super::accept_blocks::{self, AcceptBlock};
use super::pipeline::{
    ArtifactValidationReport, FAILURE_OUTPUT_CHARS, REJECTED_DRAFTS_DIR, ReadSource,
    extract_fenced_block, shared_registration_note, with_repairs, write_regenerated_plan,
};
use super::planner_call::PlanEpisode;
use super::{dry_run_fs, overview};
use crate::task_parser::TasksFile;

/// Write `plan`, the tasks.toml this generation settled on, into
/// `plan_dir`, with its plan.md and acceptance tests. `output` is the
/// planner's first reply, whose plan.md block becomes the plan's.
#[allow(clippy::too_many_arguments)]
pub(super) fn write_plan(
    plan: &str,
    accept: &[AcceptBlock],
    folded: &[String],
    repairs: &[String],
    source: &ReadSource<'_>,
    plan_dir: &Path,
    output: &str,
    slug: &str,
    quiet: bool,
) -> Result<()> {
    let validated_toml = plan;
    if let Some(regeneration) = &source.regeneration {
        write_regenerated_plan(regeneration, plan_dir, validated_toml)?;
    } else {
        std::fs::create_dir_all(plan_dir)
            .with_context(|| format!("create plan dir {}", plan_dir.display()))?;
        atomic_write_bytes(&plan_dir.join("tasks.toml"), validated_toml.as_bytes())
            .with_context(|| format!("write tasks.toml to {}", plan_dir.display()))?;
        say_out!(
            quiet,
            "📋 Wrote tasks.toml ({} bytes) to {}",
            validated_toml.len(),
            plan_dir.display()
        );
        if let Some(note) = TasksFile::parse_str(validated_toml)
            .ok()
            .and_then(|tasks| shared_registration_note(&tasks))
        {
            say_out!(quiet, "📋 {note}");
        }
        let plan_md_content = extract_fenced_block(output, "plan.md")
            .or_else(|| extract_fenced_block(output, "markdown"))
            .or_else(|| extract_fenced_block(output, "md"));
        if let Some(plan_md) = plan_md_content {
            let plan_md = with_repairs(plan_md.to_string(), repairs);
            atomic_write_bytes(&plan_dir.join("plan.md"), plan_md.as_bytes())
                .with_context(|| format!("write plan.md to {}", plan_dir.display()))?;
            say_out!(
                quiet,
                "📋 Wrote plan.md ({} bytes) to {}",
                plan_md.len(),
                plan_dir.display()
            );
        } else {
            // gap-11d870: the planner wrote no plan.md, so the plan
            // gets an overview written from its tasks.
            let plan_md = TasksFile::parse_str(validated_toml).map_or_else(
                |_| {
                    format!(
                        "---\nplan: {slug}\ntitle: {slug}\n---\n\n# {slug}\n\n\
                         Generated plan.\n"
                    )
                },
                |tasks| overview::overview_plan_md(slug, &source.content, &tasks),
            );
            let plan_md = with_repairs(plan_md, repairs);
            atomic_write_bytes(&plan_dir.join("plan.md"), plan_md.as_bytes())
                .with_context(|| format!("write plan.md to {}", plan_dir.display()))?;
        }
    }

    // 3221: the planner-written tests beside tasks.toml; a test the
    // plan already had stays unless the planner wrote it again.
    accept_blocks::write(plan_dir, accept)
        .with_context(|| format!("write the accept tests to {}", plan_dir.display()))?;
    for question in folded {
        say_out!(
            quiet,
            "📋 Decided while planning, with nobody to ask: {question}"
        );
    }
    Ok(())
}

/// The error of a generation none of whose drafts validated, `final_err`
/// the last one's, after recording its episode. `output` is the planner's
/// first reply; `rejected_drafts` the replies kept under `workdir`'s
/// `.roko/` (none survive a dry run, whose `workdir` is a scratch copy);
/// `stopped_at_cap` why the retries stopped early, if the cap stopped them.
#[allow(clippy::too_many_arguments)]
pub(super) async fn no_plan_written(
    final_err: String,
    output: &str,
    episode: &PlanEpisode<'_>,
    slug: &str,
    workdir: &Path,
    rejected_drafts: u32,
    dry_run: bool,
    stopped_at_cap: Option<String>,
    quiet: bool,
) -> anyhow::Error {
    // bug-16b798: say why the last draft was refused. A draft that
    // parsed and failed roko's checks is no fencing problem, and a
    // more capable model is unlikely to fix it.
    let unfenced = final_err.starts_with("no TOML block found")
        || final_err.starts_with("TOML block is missing");
    let checked = final_err.starts_with("generated plan violates")
        || final_err.starts_with("generated plan has")
        || final_err.starts_with("generated plan still violates");
    let has_toml_like = output.contains("[meta]") || output.contains("[[task]]");
    let reason = if unfenced {
        let fencing = if has_toml_like {
            "\nhint: The model output TOML without proper fencing. \
             Try a more capable model or check the plan_generate system prompt."
        } else {
            ""
        };
        format!(
            "The agent output ({} bytes) did not contain a parseable ```toml block.\n\
             hint: Try again, or create plans/{slug}/tasks.toml manually.{fencing}",
            output.len()
        )
    } else if checked {
        "The last draft parsed, but did not pass roko's plan checks above.\n\
         hint: these come from the request's shape or roko's plan limits, so a more \
         capable model is unlikely to help: change the request or its spec, or ask again."
            .to_string()
    } else {
        format!(
            "The last draft's TOML did not parse as a plan.\n\
             hint: Try again, or create plans/{slug}/tasks.toml manually."
        )
    };
    episode.record(output, false).await;
    say!(
        quiet,
        "--- Raw model output (first {FAILURE_OUTPUT_CHARS} chars) ---"
    );
    say!(
        quiet,
        "{}",
        crate::run::truncate(output, FAILURE_OUTPUT_CHARS)
    );
    say!(quiet, "--- End raw model output ---");
    // A dry run's drafts went with its scratch copy of the workspace.
    let drafts = if rejected_drafts > 0 && !dry_run {
        format!(
            "\nThe rejected drafts are in {}.",
            workdir
                .join(".roko")
                .join(REJECTED_DRAFTS_DIR)
                .join(slug)
                .display()
        )
    } else {
        String::new()
    };
    if let Some(reached) = stopped_at_cap {
        return anyhow!(
            "{reached}, and no draft validated, so no plan was written.\n\
             Last error: {final_err}\n\
             hint: raise `[authoring] max_generation_usd`, or pass `--max-usd` to `roko \
             plan generate`.{drafts}"
        );
    }
    anyhow!(
        "Plan generation failed after retries: no valid tasks.toml was produced.\n\
         Last error: {final_err}\n\
         {reason}{drafts}"
    )
}

/// What [`check_written`] found in the plan a generation wrote.
pub(super) struct WrittenPlanCheck {
    /// Whether the plan can run.
    pub(super) artifact_valid: bool,
    /// `plan validate`'s report of it, as the generation outcome records it.
    pub(super) validation_report: Option<ArtifactValidationReport>,
    /// bug-7a08a8: why the written plan cannot run, one line each.
    pub(super) invalid: Vec<String>,
}

/// Check the plan this generation wrote to `plan_dir`: under a dry run the
/// tasks.toml files it changed under `plans_root` (since `tasks_before`)
/// must parse, and the plan must pass `plan validate` against `workdir`.
#[allow(clippy::too_many_arguments)]
pub(super) fn check_written(
    plans_root: &Path,
    tasks_before: &HashMap<PathBuf, u64>,
    plan_dir: &Path,
    workdir: &Path,
    template_kind: crate::plan_generate::PlanTemplateKind,
    slug: &str,
    dry_run: bool,
    quiet: bool,
) -> Result<WrittenPlanCheck> {
    let generated_changed = dry_run_fs::changed_tasks_files(plans_root, tasks_before);

    let changed = dry_run_fs::changed_tasks_files(plans_root, tasks_before);
    let mut artifact_valid = true;
    let mut validation_report: Option<ArtifactValidationReport> = None;
    // bug-7a08a8: why the written plan cannot run, one line each.
    let mut invalid: Vec<String> = Vec::new();

    if dry_run {
        if changed.is_empty() {
            artifact_valid = false;
            invalid.push("no tasks.toml was written".to_string());
            say!(
                quiet,
                "warning: dry-run plan generation did not produce any tasks.toml files"
            );
        } else {
            for path in &changed {
                if let Err(err) = dry_run_fs::validate_and_print_preview(path) {
                    artifact_valid = false;
                    invalid.push(format!("{}: {err:#}", path.display()));
                    say!(
                        quiet,
                        "warning: dry-run validation failed for {}: {err:#}",
                        path.display()
                    );
                }
            }
        }
    } else if !quiet {
        dry_run_fs::warn_on_new_or_updated_tasks(plans_root, tasks_before);
    }

    let task_count = super::pipeline::generated_task_count(&generated_changed)?;
    let max_tasks =
        crate::plan_policy::effective_generated_task_limit(template_kind.max_task_count());
    if task_count > max_tasks {
        say!(
            quiet,
            "⚠️  Generated {task_count} tasks, which exceeds the `{}` template budget of {}",
            template_kind.label(),
            max_tasks
        );
    }

    // Validate the plan this call wrote, not the whole plans root: a broken
    // plan beside it must not fail the generation (bug-2d06bf).
    match crate::plan_validate::validate_plans_dir_with_workdir(plan_dir, None, Some(workdir)) {
        Ok(report) => {
            if report.totals.errors > 0 {
                artifact_valid = false;
                say!(
                    quiet,
                    "warning: artifact validation found {} error(s) and {} warning(s) for {}",
                    report.totals.errors,
                    report.totals.warnings,
                    slug
                );
            }
            invalid.extend(
                report
                    .plans
                    .iter()
                    .flat_map(|plan| &plan.diagnostics)
                    .filter(|diagnostic| {
                        diagnostic.severity == crate::plan_validate::Severity::Error
                    })
                    .map(|diagnostic| {
                        format!("{} {}", diagnostic.rule_id, diagnostic.message)
                            .replace('\n', "\n  ")
                    }),
            );
            // bug-59ed90: a check the planner left hiding its runner's
            // output is said out loud, so the person can fix it first.
            for diagnostic in report
                .plans
                .iter()
                .flat_map(|plan| &plan.diagnostics)
                .filter(|diagnostic| diagnostic.is(&crate::plan_rules::PLAN_050))
            {
                say!(
                    quiet,
                    "warning: {} {}",
                    diagnostic.rule_id,
                    diagnostic.message
                );
            }
            validation_report = serde_json::to_value(&report).ok();
            if validation_report.is_none() {
                artifact_valid = false;
                invalid.push("its validation report could not be recorded".to_string());
            }
        }
        Err(err) => {
            artifact_valid = false;
            invalid.push(format!("it could not be validated: {err:#}"));
            say!(
                quiet,
                "warning: artifact validation could not be completed for {}: {err:#}",
                slug
            );
        }
    }
    Ok(WrittenPlanCheck {
        artifact_valid,
        validation_report,
        invalid,
    })
}
