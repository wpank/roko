//! Phase 3 of plan generation: one planner reply, made a plan roko can run.
//!
//! [`DraftRepairs::extract_and_validate`] takes the tasks.toml out of a
//! planner reply, validates and fixes it (`validate_and_fix_generated_plan`),
//! repairs what the planner need not be asked to fix (gap-b95913), each
//! repair named so the plan can say what roko changed (gap-0fb7d9), and then
//! sends back, all at once (bug-16b798), whatever only the planner can fix:
//! a plan over its budgets or its tiers' size limits (3225), tasks crowded
//! with the files the source names (bug-aa93e9), new files under "no new
//! files" (bug-7c6f1b), tasks that write the plan's own files (bug-27f00b),
//! and declared context that does not exist (dropped) or runs past its file
//! (clamped, bug-1c75cc), as the runner's plan loader would refuse it.

use std::collections::HashSet;
use std::path::Path;

use indexmap::IndexMap;
use roko_core::config::routing::LadderConfig;
use roko_core::config::schema::ModelProfile;

use super::pipeline::{
    ReadSource, clamp_context_ranges_past_eof, extract_fenced_block, extract_toml_content_fallback,
    own_plan_writers, repair_generated_draft, validate_and_fix_generated_plan, wrap_command_steps,
};
use super::{
    check_reads, file_paths, named_files, runnable, sizes, source_checks, source_reads,
    symbol_reads,
};
use crate::plan_generate::PlanTemplateKind;
use crate::task_parser::TasksFile;

/// What a draft of one generation is repaired and checked against: the
/// workspace, the plan's directory, and what its source says.
pub(super) struct DraftRepairs<'a> {
    pub(super) slug: &'a str,
    pub(super) models: &'a IndexMap<String, ModelProfile>,
    pub(super) default_model: Option<&'a str>,
    /// Generated `rung` hints must name a rung of this ladder.
    pub(super) ladder: &'a LadderConfig,
    pub(super) template_kind: PlanTemplateKind,
    /// Where the planner works: the workspace, or its scratch copy under a
    /// dry run.
    pub(super) workdir: &'a Path,
    pub(super) plan_dir: &'a Path,
    pub(super) checks: &'a [source_checks::SourceCheck],
    pub(super) probe: &'a runnable::Probe,
    /// gap-9e212c: the texts whose notes may size the plan's tasks.
    pub(super) size_sources: Vec<&'a str>,
    /// bug-60ad88: the workspace documents the plan is written from, the
    /// file the source is and the documents it names, which every task
    /// reads.
    pub(super) source_documents: Vec<String>,
    /// bug-7c6f1b: a source that adds no file (phase 2.1's "No new files")
    /// gets no plan that lists one.
    pub(super) no_new_files: bool,
    /// bug-aa93e9: the files the source tells a task to delete or change,
    /// which go in that task's files; the ones it deletes count toward no
    /// size limit.
    pub(super) named: named_files::NamedFiles,
    /// gap-5c7f9a: the task count the notes for the planner state.
    stated_tasks: Option<usize>,
    pub(super) quiet: bool,
}

impl<'a> DraftRepairs<'a> {
    /// What the drafts for `source` are checked against. `documents` are the
    /// documents the source names, `source_path` the workspace file the
    /// source is, if it is one, and `workdir` the workspace itself.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        source: &'a ReadSource<'_>,
        documents: &'a [source_checks::NamedDocument],
        source_path: Option<&Path>,
        workdir: &Path,
        workdir_ref: &'a Path,
        plan_dir: &'a Path,
        checks: &'a [source_checks::SourceCheck],
        probe: &'a runnable::Probe,
        slug: &'a str,
        models: &'a IndexMap<String, ModelProfile>,
        default_model: Option<&'a str>,
        ladder: &'a LadderConfig,
        quiet: bool,
    ) -> Self {
        let size_sources: Vec<&str> = std::iter::once(source.content.as_str())
            .chain(documents.iter().map(|document| document.text.as_str()))
            .collect();
        let mut source_documents: Vec<String> = source_path
            .and_then(|path| source_reads::workspace_document(path, workdir))
            .into_iter()
            .collect();
        for document in documents {
            if !source_documents.contains(&document.path) {
                source_documents.push(document.path.clone());
            }
        }
        let no_new_files = size_sources
            .iter()
            .any(|text| file_paths::says_no_new_files(text));
        let named = named_files::named_files(&size_sources, workdir_ref);
        let stated_tasks = sizes::stated_task_count(&size_sources);
        Self {
            slug,
            models,
            default_model,
            ladder,
            template_kind: source.template,
            workdir: workdir_ref,
            plan_dir,
            checks,
            probe,
            size_sources,
            source_documents,
            no_new_files,
            named,
            stated_tasks,
            quiet,
        }
    }

    /// The task count the notes for the planner state, and `plan`'s when it
    /// differs (gap-5c7f9a).
    pub(super) fn count_off(&self, plan: &str) -> Option<(usize, usize)> {
        let stated = self.stated_tasks?;
        let drafted = TasksFile::parse_str(plan).ok()?.tasks.len();
        (drafted != stated).then_some((stated, drafted))
    }

    /// The plan in planner reply `raw`, repaired and validated, with what
    /// roko changed in it (gap-0fb7d9); or why it is refused. A fenced
    /// ```toml block comes first, then ```tasks.toml, then unfenced TOML.
    pub(super) fn extract_and_validate(
        &self,
        raw: &str,
    ) -> std::result::Result<(String, Vec<String>), String> {
        let Self {
            slug,
            models,
            default_model,
            ladder,
            template_kind,
            quiet,
            ..
        } = self;
        let quiet = *quiet;
        let toml_content = extract_fenced_block(raw, "toml")
            .or_else(|| extract_fenced_block(raw, "tasks.toml"))
            .or_else(|| extract_toml_content_fallback(raw));
        tracing::info!(
            has_toml_block = toml_content.is_some(),
            toml_block_len = toml_content.map(|s| s.len()).unwrap_or(0),
            "plan generate: fenced block extraction"
        );
        let toml_content =
            toml_content.ok_or_else(|| "no TOML block found in agent output".to_string())?;

        // Fast structural pre-check: verify required sections are present
        // before attempting a full TOML parse.
        if !toml_content.contains("[meta]") {
            return Err("TOML block is missing the required [meta] section".to_string());
        }
        if !toml_content.contains("[[task]]") {
            return Err("TOML block is missing required [[task]] entries".to_string());
        }

        // gap-4dd77d: a verify step written as its bare command is
        // that step, not a parse error and a new draft.
        let (toml_content, wrapped) = wrap_command_steps(toml_content);
        let validated =
            validate_and_fix_generated_plan(&toml_content, slug, models, *default_model, ladder)
                .map_err(|e| format!("{e:#}"))?;
        let mut parsed = TasksFile::parse_str(&validated).map_err(|error| {
            format!("generated plan failed runtime parsing after repair: {error:#}")
        })?;
        let policy = crate::plan_policy::PlanExecutionPolicy::generated_for_environment(
            template_kind.max_task_count(),
        );
        let mut repairs = wrapped;
        repairs.extend(self.repair(&mut parsed, policy));
        let validated = if repairs.is_empty() {
            validated
        } else {
            for repair in &repairs {
                say!(quiet, "  Repaired the draft: {repair}");
            }
            tracing::info!(?repairs, "plan generate: repaired the draft");
            toml::to_string_pretty(&parsed)
                .map_err(|error| format!("re-serialize the repaired draft: {error}"))?
        };
        let refusals = self.refusals(&parsed, policy);
        if !refusals.is_empty() {
            return Err(refusals.join("\n"));
        }
        self.fit_context(&parsed, validated, repairs)
    }

    /// Repair what the planner need not be asked to fix in `parsed`
    /// (gap-b95913), under `policy`, and say what changed.
    fn repair(
        &self,
        parsed: &mut TasksFile,
        policy: crate::plan_policy::PlanExecutionPolicy,
    ) -> Vec<String> {
        let Self {
            workdir: workdir_ref,
            checks,
            probe,
            size_sources,
            source_documents,
            no_new_files,
            named,
            ..
        } = self;
        let no_new_files = *no_new_files;
        // gap-b95913: what the planner need not be asked to fix; and
        // gap-dc5d7c: a step that covers a source check by its id names
        // a criterion of its task that states the check.
        let mut repairs = Vec::new();
        repairs.extend(repair_generated_draft(
            parsed,
            policy,
            workdir_ref,
            source_documents,
        ));
        // bug-7c6f1b: under "No new files", a `files` path the
        // workspace lacks names the file of that name its task reads;
        // bug-ce1e4b: never one the source names.
        repairs.extend(file_paths::repair_file_paths(
            parsed,
            workdir_ref,
            no_new_files,
            size_sources,
        ));
        // bug-60ad88: every task reads the documents the plan is
        // written from.
        // The documents are no part of a generated task's budget;
        // the lane that runs the plan still caps its reads.
        repairs.extend(source_reads::repair_source_reads(
            parsed,
            workdir_ref,
            source_documents,
            crate::plan_policy::PlanExecutionPolicy::for_environment().max_read_files_per_task,
        ));
        // bug-417c4a: a symbol a task anchors in a file it does not
        // read brings that file into its reads, or becomes a note
        // when no file holds it yet, instead of a new draft.
        repairs.extend(symbol_reads::repair_symbol_anchors(
            parsed,
            workdir_ref,
            policy,
        ));
        // bug-aa93e9: a file the source tells a task to delete or
        // change is in the files of the task that changes it, and the
        // files a task deletes count toward none of its size limits,
        // here and below.
        repairs.extend(named_files::repair_named_files(parsed, named));
        // gap-708931: a task that owns one file of a shorthand pair
        // (`plugin/PluginEditor.h/.cpp`) owns the other too.
        repairs.extend(named_files::repair_shorthand_pairs(
            parsed,
            size_sources,
            workdir_ref,
        ));
        // gap-9e212c: a task whose size its source states gets the
        // smallest tier that covers it.
        repairs.extend(named_files::sized(parsed, &named.deleted, |plan| {
            sizes::repair_tiers(plan, size_sources, policy)
        }));
        repairs.extend(source_checks::normalize_covers(parsed, checks));
        // bug-96115c: a check the source names as the plan's final check
        // runs in `[[meta.verify]]`, its command unchanged.
        repairs.extend(source_checks::add_plan_checks(parsed, checks));
        // gap-ecafde: a pytest step without pytest runs as unittest, and a
        // test file a task's check needs joins its files.
        repairs.extend(runnable::repair(parsed, workdir_ref, probe));
        // bug-d758f6: an implementer keeps its role's own tools, a shell
        // and edit_file among them, whatever list the planner copied.
        repairs.extend(runnable::repair_shell_tools(parsed));
        // bug-df9aff: a task that creates a file may write it, and a task
        // waits for the tasks that write the modules its tests import.
        repairs.extend(runnable::repair_write_tools(parsed, workdir_ref));
        repairs.extend(runnable::repair_dependencies(parsed, workdir_ref));
        // bug-daa54e: a task that creates a C or C++ source lists the
        // CMake file that must name it, unless a task it waits for
        // globs it in (bug-7a5aca).
        repairs.extend(runnable::repair_build_lists(
            parsed,
            workdir_ref,
            size_sources,
        ));
        // bug-8fe462: a step that cannot run, over checks roko has the
        // commands for, runs those commands.
        let stuck = runnable::problems(parsed, workdir_ref, probe);
        repairs.extend(source_checks::apply_runs(parsed, checks, &stuck));
        // gap-8b1f4f: a check that comes with its own command is never
        // dropped, so its task runs it below.
        repairs.extend(source_checks::refuse_drops(parsed, checks));
        // bug-72dc0d: each source check whose command roko knows runs in
        // the task that owns it, whatever command the planner wrote.
        let stuck = runnable::problems(parsed, workdir_ref, probe);
        // gap-4cca5f: a task takes the tier it will have first, for its
        // size and a step for each check it is given, so the checks get
        // steps of their own up to that tier's room.
        let wanted = source_checks::steps_wanted(parsed, checks, &stuck);
        repairs.extend(named_files::sized(parsed, &named.deleted, |plan| {
            sizes::raise_tiers_for(plan, policy, &wanted)
        }));
        repairs.extend(source_checks::assign_runs(parsed, checks, &stuck, |task| {
            policy.tier_size_limits(task.tier_class()).max_verify_steps
        }));
        // bug-56a806: a step that runs a source check's command runs the
        // source's commands alone, without a guard of the planner's own.
        repairs.extend(source_checks::run_exactly(parsed, checks, |task| {
            policy.tier_size_limits(task.tier_class()).max_verify_steps
        }));
        // bug-8723fc: an implementer with no check builds with the
        // workspace's own build system, never one it lacks.
        repairs.extend(runnable::repair_build_checks(parsed, workdir_ref, probe));
        // bug-3d0414: a criterion no step covers that quotes one
        // step's command whole is that step's.
        repairs.extend(source_checks::cover_quoted_criteria(parsed));
        // gap-5db3d9: a task reads the test each of its new checks
        // runs, as the source names it, and the header of each source
        // it changes and reads, outside its read budget; the lane that
        // runs the plan still caps its reads.
        repairs.extend(check_reads::repair_check_reads(
            parsed,
            workdir_ref,
            size_sources,
            policy,
            crate::plan_policy::PlanExecutionPolicy::for_environment().max_read_files_per_task,
        ));
        // gap-4dd77d: a task over its tier's size limits takes the
        // smallest tier it fits, as the size check suggests, instead
        // of a new draft; a task no tier fits still goes back. The
        // raise before assign_runs left out the steps added since.
        repairs.extend(named_files::sized(parsed, &named.deleted, |plan| {
            sizes::raise_tiers(plan, policy)
        }));
        repairs
    }

    /// Why `parsed` goes back to the planner: every gate's findings at
    /// once (bug-16b798), or none.
    fn refusals(
        &self,
        parsed: &TasksFile,
        policy: crate::plan_policy::PlanExecutionPolicy,
    ) -> Vec<String> {
        let Self {
            template_kind,
            workdir: workdir_ref,
            plan_dir,
            no_new_files,
            named,
            ..
        } = self;
        // bug-16b798: every gate's findings go back at once, so that one
        // fix-up can answer them all (phase 2's budget findings hid its
        // tier-size ones until the next draft).
        let mut refusals = Vec::new();
        let listed = |lines: Vec<String>| {
            lines
                .iter()
                .map(|line| format!("  - {line}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let sized_plan = named_files::without_deleted(parsed, &named.deleted);
        let policy_issues = crate::plan_policy::validate_plan_budgets(&sized_plan, policy);
        if !policy_issues.is_empty() {
            refusals.push(format!(
                "generated plan violates the `{}` structural budget:\n{}",
                template_kind.label(),
                listed(policy_issues.iter().map(ToString::to_string).collect())
            ));
        }
        // 3225 (decision 3203): a task over the size limits of every
        // tier is a spec defect the planner fixes, by a split, before
        // a cheap model meets it. One a higher tier fits was raised
        // above (gap-4dd77d, which Will kept on 2026-10-27 over 3203's
        // rule that tiers are never raised automatically): a new
        // draft cost a planner call and, in phase 4.3, the checks the
        // regeneration had put back.
        let size_issues = crate::plan_policy::validate_tier_sizes(&sized_plan, policy);
        if !size_issues.is_empty() {
            refusals.push(format!(
                "generated plan has tasks over their tier's size limits; split each \
                 on independent outputs with disjoint files, or raise its tier:\n{}",
                listed(size_issues.iter().map(ToString::to_string).collect())
            ));
        }
        // bug-aa93e9: a task over its files limit with files the
        // source tells it to change is split, never cut down: roko
        // puts back each such file it leaves out.
        let crowded = named_files::crowded_tasks(
            &sized_plan,
            named,
            policy_issues.iter().chain(&size_issues),
        );
        if !crowded.is_empty() {
            refusals.push(format!(
                "generated plan has tasks over their files limit with the files the \
                 source tells them to change; roko puts back any of those a task leaves \
                 out, so split each such task into tasks that change fewer:\n{}",
                listed(crowded)
            ));
        }
        if *no_new_files {
            let added = file_paths::new_files(parsed, workdir_ref);
            if !added.is_empty() {
                refusals.push(format!(
                    "generated plan lists files that do not exist, but the source says no \
                     new files: each task changes files the workspace has:\n{}",
                    listed(added)
                ));
            }
        }
        // bug-27f00b: the plan roko writes is the plan. A task that writes
        // into its directory writes a plan, not what the request asks for.
        let own_writers = own_plan_writers(parsed, plan_dir, workdir_ref);
        if !own_writers.is_empty() {
            refusals.push(format!(
                "generated plan has tasks that write the plan's own files, but the plan roko \
                 writes is the plan: its tasks build what the request asks for and write the \
                 project's files (a spec goes in `docs/spec.md`, in one task):\n{}",
                listed(own_writers)
            ));
        }
        refusals
    }

    /// `parsed`, serialized as `validated`, as the runner's plan loader takes
    /// it: its declared context that does not exist dropped and its line
    /// ranges that run past their file clamped (bug-1c75cc), each change
    /// added to `repairs`; or why the loader would still refuse it.
    fn fit_context(
        &self,
        parsed: &TasksFile,
        validated: String,
        mut repairs: Vec<String>,
    ) -> std::result::Result<(String, Vec<String>), String> {
        let (workdir_ref, plan_dir) = (self.workdir, self.plan_dir);
        // Run the same context check that plan_loader.rs enforces at
        // load time so the written tasks.toml is guaranteed to pass.
        // Whether tasks.toml is saved is left out: it is not written
        // yet.
        let mut ctx_violations = crate::plan_policy::validate_plan_context(
            parsed,
            workdir_ref,
            plan_dir,
            crate::plan_policy::PlanExecutionPolicy::for_environment(),
            &crate::plan_policy::PlanOutputs::new(),
            &crate::plan_policy::PlanOutputs::new(),
        );
        ctx_violations.retain(|v| !v.rule.checks_saved_file);

        if ctx_violations.is_empty() {
            return Ok((validated, repairs));
        }

        // Collect paths flagged as PLAN_CONTEXT_MISSING and drop them
        // so the written tasks.toml always passes the loader's check.
        let missing_paths: HashSet<String> = ctx_violations
            .iter()
            .filter(|v| v.rule == &crate::plan_rules::PLAN_CONTEXT_MISSING)
            .filter_map(|v| {
                v.message
                    .strip_prefix("declared context file `")
                    .and_then(|s| s.find('`').map(|end| s[..end].to_string()))
            })
            .collect();

        // bug-1c75cc: a range that starts inside its file but ends past
        // its end (a planner counting the empty line after the final
        // newline) is clamped to the file instead of costing the plan.
        let mut fixed = parsed.clone();
        let clamped = clamp_context_ranges_past_eof(&mut fixed, workdir_ref);

        if missing_paths.is_empty() && clamped == 0 {
            // Nothing here can be repaired.
            return Err(format!(
                "generated plan violates execution context policy:\n{}",
                ctx_violations
                    .iter()
                    .map(|v| format!("  - {v}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }

        // Drop the unreachable entries and re-serialize.
        for task in &mut fixed.tasks {
            if let Some(ctx) = task.context.as_mut() {
                ctx.read_files.retain(|f| !missing_paths.contains(&f.path));
            }
        }
        let re_serialized = toml::to_string_pretty(&fixed)
            .map_err(|e| format!("re-serialize after dropping missing read_files: {e}"))?;
        let re_parsed = TasksFile::parse_str(&re_serialized)
            .map_err(|e| format!("re-parse after dropping missing read_files: {e}"))?;

        // Second context check — must be clean now.
        let mut remaining = crate::plan_policy::validate_plan_context(
            &re_parsed,
            workdir_ref,
            plan_dir,
            crate::plan_policy::PlanExecutionPolicy::for_environment(),
            &crate::plan_policy::PlanOutputs::new(),
            &crate::plan_policy::PlanOutputs::new(),
        );
        remaining.retain(|v| !v.rule.checks_saved_file);

        if remaining.is_empty() {
            if !missing_paths.is_empty() {
                let mut missing: Vec<&str> = missing_paths.iter().map(String::as_str).collect();
                missing.sort_unstable();
                repairs.push(format!(
                    "dropped context files that do not exist: `{}`",
                    missing.join("`, `")
                ));
            }
            if clamped > 0 {
                repairs.push(format!(
                    "clamped {clamped} context line range(s) to the end of their file"
                ));
            }
            Ok((re_serialized, repairs))
        } else {
            Err(format!(
                "generated plan still violates execution context policy \
                 after dropping {} missing read_files and clamping {clamped} line \
                 ranges:\n{}",
                missing_paths.len(),
                remaining
                    .iter()
                    .map(|v| format!("  - {v}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ))
        }
    }
}
