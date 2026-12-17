//! Phase 1 of plan generation: what the planner reads besides its source.
//!
//! [`gather`] builds the planner's task prompt: the source within the
//! planner's budget (gap-2623b2), then the request's own context, a map of
//! the repository (or, without one, what the workspace holds, bug-27f00b),
//! what has kept failing there (backlog 4126), the checks the source states
//! or the documents it names state (gap-dc5d7c), with the commands that run
//! them on this machine (gap-ecafde, bug-8fe462), the test runners this
//! machine has, and for an unattended plan, that nobody answers its
//! questions (bug-7a08a8). The checks, the documents and the machine probe
//! are what the later phases check the planner's drafts against.

use std::path::Path;
use std::time::Instant;

use indexmap::IndexMap;
use roko_core::config::schema::ModelProfile;

use super::pipeline::{
    PlannerBudget, ReadSource, UNATTENDED_PLANNER_NOTE, known_failure_patterns, plan_task_prompt,
    planner_context_window, workspace_note,
};
use super::{runnable, source_checks};

/// What the planner is asked, and what its drafts are checked against.
pub(super) struct PlannerInputs {
    /// The checks the source states, or those of the documents it names.
    pub(super) checks: Vec<source_checks::SourceCheck>,
    /// The documents the source names, read when it states no check itself.
    pub(super) documents: Vec<source_checks::NamedDocument>,
    /// What this machine can run (gap-ecafde).
    pub(super) probe: runnable::Probe,
    /// How much of its source the planner reads inline.
    pub(super) budget: PlannerBudget,
    /// The planner's task prompt.
    pub(super) task_prompt: String,
    /// How long the repository context took, in ms, for the phase timing log.
    pub(super) context_ms: u128,
}

/// The planner's task prompt for `source`, and what its drafts are checked
/// against. `workdir` is the workspace, `workdir_ref` where the planner
/// works (a scratch copy of it under a dry run).
#[allow(clippy::too_many_arguments)]
pub(super) async fn gather(
    source: &ReadSource<'_>,
    slug: &str,
    workdir: &Path,
    workdir_ref: &Path,
    context: Option<&str>,
    unattended: bool,
    models: &IndexMap<String, ModelProfile>,
    planner_model: &str,
    template_guidance: &str,
    quiet: bool,
) -> PlannerInputs {
    // Build repo context to ground the planning agent in actual repository
    // structure. Keywords come from the plan slug and the source's title.
    let t_phase = Instant::now();
    let title = source.title.as_str();
    let mut feature_keywords: Vec<String> = slug
        .split(|c: char| c == '-' || c == '_' || c.is_whitespace())
        .chain(title.split(|c: char| c == '-' || c == '_' || c.is_whitespace()))
        .filter(|w| w.len() >= 3)
        .map(|w| w.to_lowercase())
        .collect();
    feature_keywords.sort_unstable();
    feature_keywords.dedup();
    feature_keywords.truncate(10);
    let keyword_refs: Vec<&str> = feature_keywords.iter().map(String::as_str).collect();
    // Skip repo context scanning for workspaces without source code
    // (e.g. freshly-initialized workspaces from `roko init`).
    let has_source_code = workdir_ref.join("src").is_dir()
        || workdir_ref.join("crates").is_dir()
        || workdir_ref.join("lib").is_dir()
        || workdir_ref.join("Cargo.toml").is_file()
        || workdir_ref.join("package.json").is_file();
    let repo_context_section: Option<String> = if has_source_code {
        match crate::repo_context::build_repo_context(workdir_ref, &keyword_refs).await {
            Ok(repo_context) => {
                if !repo_context.context_root_verified {
                    say!(
                        quiet,
                        "warning: repository context not verified for keywords {:?}; \
                         generated plan may reference nonexistent code.",
                        feature_keywords
                    );
                }
                Some(repo_context.to_prompt_section())
            }
            Err(err) => {
                say!(
                    quiet,
                    "warning: repository context unavailable for keywords {:?}: {err}",
                    feature_keywords
                );
                None
            }
        }
    } else {
        None // Empty workspace — skip context scanning
    };
    let context_ms = t_phase.elapsed().as_millis();
    let mut extra = String::new();
    if let Some(context) = context.map(str::trim).filter(|context| !context.is_empty()) {
        extra.push_str("\n\n");
        extra.push_str(context);
    }
    if let Some(repo_context) = &repo_context_section {
        extra.push_str("\n\n---\n\n");
        extra.push_str(repo_context);
    } else {
        // bug-27f00b: without a repository map, the planner still sees
        // what the workspace holds, and that a new file is a task's to
        // create.
        extra.push_str("\n\n---\n\n");
        extra.push_str(&workspace_note(workdir_ref));
    }
    // What has kept failing in the crates the source touches, and what
    // fixed it (backlog 4126). Nothing withholds the block yet, so its
    // pattern ids are logged for a later plan-level arm to measure it.
    if let Some((patterns, pattern_ids)) = known_failure_patterns(workdir, &source.content) {
        tracing::info!(
            slug,
            ?pattern_ids,
            "plan generate: known failure patterns in the planner prompt"
        );
        extra.push_str("\n\n---\n\n");
        extra.push_str(&patterns);
    }
    // gap-dc5d7c: the checks the source states, each to be kept as a
    // verify step or dropped with a reason.
    let mut checks = source_checks::source_checks(&source.content);
    // Round v7, phase 0: a chat host that read a spec sends a summary
    // that names it and states no check. Such a request is planned with
    // the checks of the documents it names, which the planner reads.
    let documents = if checks.is_empty() {
        let mut documents = source_checks::named_documents(&source.content, workdir_ref);
        documents.retain(|document| !source_checks::source_checks(&document.text).is_empty());
        checks = source_checks::document_checks(&documents);
        documents
    } else {
        Vec::new()
    };
    if !documents.is_empty() {
        let names: Vec<String> = documents
            .iter()
            .map(|document| format!("`{}`", document.path))
            .collect();
        say_out!(
            quiet,
            "📋 The {} states no checks itself; planning with the {} checks of {}",
            source.kind,
            checks.len(),
            names.join(", ")
        );
        let chars =
            PlannerBudget::for_context_window(planner_context_window(models, planner_model))
                .source_chars;
        extra.push_str("\n\n---\n\n");
        extra.push_str(&source_checks::documents_block(
            &documents,
            &source.kind,
            chars,
        ));
    }
    // gap-ecafde: what this machine can run; bug-8fe462: the commands
    // that run checks stated as unittest ids, wildcards expanded.
    let probe = runnable::Probe::default();
    source_checks::attach_runs(&mut checks, workdir_ref, &probe);
    if !checks.is_empty() {
        tracing::info!(
            slug,
            checks = checks.len(),
            "plan generate: source checks in the planner prompt"
        );
        extra.push_str("\n\n---\n\n");
        extra.push_str(&source_checks::planner_block(
            &checks,
            &source_checks::checks_stated_by(&source.kind, &documents),
        ));
    }
    // gap-ecafde: the test runners this machine has, which a check must
    // use to be able to pass.
    if let Some(runners) = runnable::runners_block(workdir_ref, &probe) {
        extra.push_str("\n\n---\n\n");
        extra.push_str(&runners);
    }
    if unattended {
        extra.push_str("\n\n---\n\n");
        extra.push_str(UNATTENDED_PLANNER_NOTE);
    }

    // A planner with a large context window sees the whole source
    // (gap-2623b2); the old fixed caps are the floor.
    let budget = PlannerBudget::for_context_window(planner_context_window(models, planner_model));
    let task_prompt = plan_task_prompt(source, slug, budget, template_guidance, &extra);
    PlannerInputs {
        checks,
        documents,
        probe,
        budget,
        task_prompt,
        context_ms,
    }
}
